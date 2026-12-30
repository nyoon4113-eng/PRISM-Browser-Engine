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
use prism_core::Map;
use prism_css::Family;
use prism_layout::{Font, Metrics};
use rustybuzz::{Direction, Feature, Script, ShapePlan, ttf_parser};
use std::collections::HashMap;
use std::hash::{BuildHasher, BuildHasherDefault};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering::Relaxed};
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
    /// Which cut of a variable font it is, as fonts count it.
    pub coords: Box<[i16]>,
    /// The letters it is used for, from and to; empty for all it has.
    letters: Box<[(u32, u32)]>,
    /// Its metrics at a size of one pixel.
    pub metrics: Metrics,
    /// Pixels per font unit at a size of one pixel.
    pub scale: f32,
    /// The glyph for a space, and how wide it is at a size of one pixel.
    pub space: (u32, f32),
    /// Which ASCII letters it has, one bit each, so the common case needs
    /// no lookup in the font's tables.
    ascii: u128,
    /// How much nearer a space brings the ASCII letter after it, in font
    /// units; `i32::MIN` until it is asked for (see [`Face::space_kern`]).
    space_kerns: [AtomicI32; 128],
    /// Shaping plans made so far: which of the font's lookups apply to a
    /// direction and script. Making one reads the font's tables, so they
    /// are kept, as HarfBuzz's plan cache does.
    plans: Mutex<Vec<Plan>>,
}

impl Face {
    fn new(data: &'static [u8], index: u32) -> Option<Face> {
        Face::cut(data, index, None, "", &[])
    }

    /// The face at `weight` and `axes`, if it comes in all of them, for
    /// `letters`.
    fn cut(
        data: &'static [u8],
        index: u32,
        weight: Option<f32>,
        axes: &str,
        letters: &[(u32, u32)],
    ) -> Option<Face> {
        let mut hb = rustybuzz::Face::from_slice(data, index)?;
        if let Some(value) = weight.filter(|_| hb.is_variable()) {
            let at = |tag: &[u8; 4], value: f32| rustybuzz::Variation {
                tag: ttf_parser::Tag::from_bytes(tag),
                value,
            };
            // The width is the usual one, whatever the font starts at.
            let mut all = vec![at(b"wght", value), at(b"wdth", 100.0)];
            for one in axes.split(", ") {
                let (tag, value) = one.rsplit_once(' ').unwrap_or_default();
                let tag = tag.trim_matches('"').as_bytes().try_into();
                if let (Ok(tag), Ok(value)) = (tag, value.parse()) {
                    all.push(at(tag, value));
                }
            }
            hb.set_variations(&all);
        }
        let for_it = |ch: u32| letters.is_empty() || letters.iter().any(|l| l.0 <= ch && ch <= l.1);
        let coords = hb.variation_coordinates().iter().map(|c| c.get()).collect();
        let t: &ttf_parser::Face = &hb;
        let scale = 1.0 / f32::from(t.units_per_em().max(1));
        let metrics = Metrics {
            ascent: f32::from(t.ascender()) * scale,
            descent: -f32::from(t.descender()) * scale,
            line_gap: f32::from(t.line_gap()) * scale,
            x_height: t.x_height().map_or(0.5, |x| f32::from(x) * scale),
            cap_height: t
                .capital_height()
                .map_or(f32::from(t.ascender()) * scale, |x| f32::from(x) * scale),
            zero_width: 0.5,
        };
        let zero = t.glyph_index('0').and_then(|g| t.glyph_hor_advance(g));
        let metrics = Metrics {
            zero_width: zero.map_or(0.5, |w| f32::from(w) * scale),
            ..metrics
        };
        let space = t.glyph_index(' ').map_or((0, 0.25), |g| {
            let advance = t.glyph_hor_advance(g).unwrap_or(0);
            (u32::from(g.0), f32::from(advance) * scale)
        });
        let ascii = (0..128u8)
            .filter(|&b| for_it(b.into()) && t.glyph_index(char::from(b)).is_some())
            .fold(0, |bits, b| bits | 1u128 << b);
        Some(Face {
            data,
            index,
            hb,
            coords,
            letters: letters.into(),
            metrics,
            scale,
            space,
            ascii,
            space_kerns: std::array::from_fn(|_| AtomicI32::new(i32::MIN)),
            plans: Mutex::default(),
        })
    }

    /// What kerning adds to the advance of a space before `next`, in font
    /// units: Arial's letters A, T and Y sit closer to one. Words are
    /// shaped alone, so this is all of the next word that one can feel.
    pub fn space_kern(&self, next: char, work_out: impl FnOnce(&Face) -> i32) -> i32 {
        let Some(kept) = self.space_kerns.get(next as usize) else {
            return 0;
        };
        match kept.load(Relaxed) {
            i32::MIN => {
                let kern = work_out(self);
                kept.store(kern, Relaxed);
                kern
            }
            kern => kern,
        }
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
        let c = ch as u32;
        if !self.letters.is_empty() && !self.letters.iter().any(|&(a, b)| (a..=b).contains(&c)) {
            return false;
        }
        let t: &ttf_parser::Face = &self.hb;
        t.glyph_index(ch).is_some()
    }
}

/// What a run's font list comes to: the faces of its families that exist,
/// in order, each the best match for its weight and slant.
type Key = (Arc<[Family]>, u16, bool);

/// Keys from here on are for the fonts pages brought along.
const WEB: u32 = 1 << 31;
/// The mark of a font on this computer among the files pages brought along.
const LOCAL: u32 = 1 << 30;
/// The bytes of fonts from pages that are kept at most. Drawn pages hold on
/// to them, so they stay as long as PRISM runs, each once.
const MOST_WEB: usize = 192 << 20;

/// The fonts pages brought along.
/// A file, a weight, a place on its other axes, and letters.
type Cut = (u32, u16, Box<str>, Box<[(u32, u32)]>);

#[derive(Default)]
struct Web {
    /// Their files, and what each has in it by a hash.
    files: Vec<&'static [u8]>,
    known: HashMap<u64, Vec<u32>>,
    bytes: usize,
    /// The cuts of them that are used.
    faces: Vec<&'static Face>,
    cuts: HashMap<Cut, Option<u32>>,
}

/// The fonts on this computer, and those that pages brought along.
pub struct FontDb {
    infos: Vec<Info>,
    /// Faces by lowercased family name.
    families: HashMap<String, Vec<u32>>,
    faces: Vec<OnceLock<Option<Face>>>,
    /// Font files read so far, by path; faces of one `.ttc` file share it.
    files: Mutex<HashMap<PathBuf, Option<&'static [u8]>>>,
    picked: RwLock<Map<Key, Arc<[u32]>>>,
    web: RwLock<Web>,
    /// The family each letter no page font had fell back to.
    fallbacks: RwLock<HashMap<char, Option<String>>>,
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
            web: RwLock::default(),
            fallbacks: RwLock::default(),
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

    /// Which cut of its variable font face `key` is, for drawing.
    pub fn coords(&self, key: u32) -> &[i16] {
        self.face(key).map_or(&[], |f| &f.coords)
    }

    /// Keeps the file of a font a page brought along, if it is one.
    pub(crate) fn keep(&self, file: Vec<u8>) -> Option<u32> {
        let hash = BuildHasherDefault::<prism_core::Fx>::default().hash_one(&file);
        let mut web = self.web.write().unwrap_or_else(PoisonError::into_inner);
        let same = web.known.get(&hash).into_iter().flatten();
        if let Some(&old) = same.into_iter().find(|&&i| web.files[i as usize] == file) {
            return Some(old);
        }
        if web.bytes + file.len() > MOST_WEB {
            return None;
        }
        let read = || ttf_parser::Face::parse(&file, 0).is_ok();
        std::panic::catch_unwind(read).ok().filter(|&ok| ok)?;
        web.bytes += file.len();
        let id = web.files.len() as u32;
        web.files.push(file.leak());
        web.known.entry(hash).or_default().push(id);
        Some(id)
    }

    /// The key of font `file` at `weight`, for `letters`.
    pub(crate) fn cut(
        &self,
        file: u32,
        weight: f32,
        axes: &str,
        letters: &[(u32, u32)],
    ) -> Option<u32> {
        // A font on this computer that a page gave a name.
        if file & LOCAL != 0 {
            return Some(file & !LOCAL);
        }
        let key = (file, weight as u16, axes.into(), letters.into());
        if let Some(&known) = self.web().cuts.get(&key) {
            return known;
        }
        let data = self.web().files[file as usize];
        let read = || Face::cut(data, 0, Some(weight), axes, letters);
        let face = std::panic::catch_unwind(read).ok().flatten();
        let mut web = self.web.write().unwrap_or_else(PoisonError::into_inner);
        let made = face.map(|face| {
            web.faces.push(Box::leak(Box::new(face)));
            WEB + web.faces.len() as u32 - 1
        });
        web.cuts.insert(key, made);
        made
    }

    /// The font of this name on this computer, as [`FontDb::cut`] takes it.
    pub(crate) fn local(&self, name: &str, weight: u16, italic: bool) -> Option<u32> {
        let family = Family::Named(name.into());
        self.face_of(&family, weight, italic).map(|f| f | LOCAL)
    }

    fn web(&self) -> std::sync::RwLockReadGuard<'_, Web> {
        self.web.read().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn face(&self, key: u32) -> Option<&Face> {
        if key & WEB != 0 {
            return self.web().faces.get((key & !WEB) as usize).copied();
        }
        let info = self.infos.get(key as usize)?;
        self.faces[key as usize]
            .get_or_init(|| Face::new(self.file(info)?, info.index))
            .as_ref()
    }

    /// The bytes of `info`'s font file, mapped the first time they are asked for.
    fn file(&self, info: &Info) -> Option<&'static [u8]> {
        *self
            .files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(info.path.clone())
            .or_insert_with(|| read(&info.path))
    }

    /// Whether face `key` has `ch`, for a font that is only being tried.
    /// A face not yet loaded is asked through its character map alone:
    /// loading it for shaping reads all its substitution and positioning
    /// tables into memory, hundreds of KB for some scripts, which a font
    /// that is tried and passed over never needs.
    fn has(&self, key: u32, ch: char) -> bool {
        let Some(info) = self.infos.get(key as usize) else {
            return false;
        };
        if let Some(face) = self.faces[key as usize].get() {
            return face.as_ref().is_some_and(|f| f.covers(ch));
        }
        self.file(info).is_some_and(|data| {
            ttf_parser::Face::parse(data, info.index).is_ok_and(|t| t.glyph_index(ch).is_some())
        })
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
            if let Some(face) = self.face_of(family, key.1, key.2)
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

    /// The face of one family of a list, under its own name or the one it
    /// goes by here.
    pub(crate) fn face_of(&self, family: &Family, weight: u16, italic: bool) -> Option<u32> {
        let names: Vec<&str> = match family {
            Family::Generic(g) => system::GENERIC
                .get(usize::from(*g))
                .map_or(&[][..], |n| *n)
                .to_vec(),
            Family::Named(name) => {
                let alias = system::ALIASES
                    .iter()
                    .find(|a| a.0.eq_ignore_ascii_case(name))
                    .map(|a| a.1);
                std::iter::once(&**name).chain(alias).collect()
            }
        };
        names
            .iter()
            .find_map(|name| self.best(&name.to_lowercase(), weight, italic))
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
            self.has(face, ch).then_some(face)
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
                        .is_some_and(|faces| self.has(faces[0], ch))
                };
                let family = system::fallback(ch)
                    .into_iter()
                    .chain(system::FALLBACK.iter().map(|&n| n.to_owned()))
                    .find(covers)
                    .or_else(|| script_family(ch).filter(covers));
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

/// Unicode blocks of scripts the fallback list leaves out, with the name
/// Noto gives its font for each, like "bengali" for Noto Sans Bengali.
const SCRIPTS: &[(u32, u32, &str)] = &[
    (0x0530, 0x058F, "armenian"),
    (0x0700, 0x074F, "syriac"),
    (0x0780, 0x07BF, "thaana"),
    (0x0980, 0x09FF, "bengali"),
    (0x0A00, 0x0A7F, "gurmukhi"),
    (0x0A80, 0x0AFF, "gujarati"),
    (0x0B00, 0x0B7F, "oriya"),
    (0x0B80, 0x0BFF, "tamil"),
    (0x0C00, 0x0C7F, "telugu"),
    (0x0C80, 0x0CFF, "kannada"),
    (0x0D00, 0x0D7F, "malayalam"),
    (0x0D80, 0x0DFF, "sinhala"),
    (0x0E80, 0x0EFF, "lao"),
    (0x0F00, 0x0FFF, "tibetan"),
    (0x1000, 0x109F, "myanmar"),
    (0x10A0, 0x10FF, "georgian"),
    (0x1200, 0x139F, "ethiopic"),
    (0x13A0, 0x13FF, "cherokee"),
    (0x1780, 0x17FF, "khmer"),
    (0x1800, 0x18AF, "mongolian"),
];

/// The one Noto family made for `ch`'s script, if the fallback list leaves
/// that script out. Looking it up by block means only that one font is
/// opened, not every font on the system.
fn script_family(ch: char) -> Option<String> {
    let c = ch as u32;
    let &(_, _, name) = SCRIPTS
        .iter()
        .find(|&&(lo, hi, _)| (lo..=hi).contains(&c))?;
    Some(format!("noto sans {name}"))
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
    fn a_script_the_list_leaves_out_gets_its_own_noto_font() {
        assert_eq!(
            script_family('\u{0985}').as_deref(),
            Some("noto sans bengali")
        );
        assert_eq!(
            script_family('\u{0B95}').as_deref(),
            Some("noto sans tamil")
        );
        assert_eq!(script_family('a'), None);
    }

    #[test]
    fn trying_a_font_does_not_load_it_for_shaping() {
        let db = FontDb::system();
        let Some(key) = (0..db.len() as u32).find(|&k| db.has(k, 'a')) else {
            return; // A computer with no fonts has nothing to try.
        };
        assert!(db.faces[key as usize].get().is_none());
        assert!(db.covers(key, 'a'));
        assert!(db.faces[key as usize].get().is_some());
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
