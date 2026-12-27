// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The canvases of a page or a worker: what their scripts draw on them, and
//! what the scripts ask of them.

use prism_canvas::{Canvas, Line, Outliner, Pixmap, Sources};
use prism_css::{Color, Family, GENERIC_FAMILIES};
use prism_image::Picture;
use prism_layout::{Edge, Font, Run, Shaper};
use prism_paint::Pictures;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Canvases with a number from here on are not elements of the page.
pub(crate) const LOOSE: u32 = 0x8000_0000;

/// The most pixels all canvases of a page may have.
const MOST: u64 = 1 << 28;

type Outlines = HashMap<(u32, u32), Option<Arc<Vec<Edge>>>>;

pub(crate) struct Canvases {
    all: HashMap<u32, Canvas>,
    /// Those that show something their page may not read: pictures of
    /// other sites.
    secret: HashSet<u32>,
    /// Elements of the page drawn on since the last frame.
    pub drawn: HashSet<u32>,
    /// Canvases without an element that show on one: by that element.
    shows: HashMap<u32, u32>,
    /// Those that are drawn on with WebGL.
    #[cfg(feature = "webgl")]
    glasses: HashMap<u32, crate::glass::Glass>,
    inks: Inks,
}

/// What drawing needs, besides the canvas drawn on.
struct Inks {
    shaper: Arc<dyn Shaper>,
    /// Pictures made ready, with what they were made of. Canvases are here
    /// by their number, and what they were like then.
    ready: HashMap<String, (usize, Arc<Pixmap>)>,
    outlines: Outlines,
}

/// Where pictures of the page come from, and whose they are.
pub(crate) struct Album<'a> {
    pub pictures: &'a mut Pictures,
    /// Whether the page may read the picture at this address.
    pub own: &'a dyn Fn(&str) -> bool,
}

struct Around<'a> {
    all: &'a HashMap<u32, Canvas>,
    secret: &'a HashSet<u32>,
    inks: &'a mut Inks,
    album: Option<Album<'a>>,
    /// Something was drawn that the page may not read.
    saw_secret: bool,
}

impl Sources for Around<'_> {
    fn picture(&mut self, kind: u32, id: u32, name: &str) -> Option<Arc<Pixmap>> {
        let ready = &mut self.inks.ready;
        if ready.len() > 200 {
            ready.clear();
        }
        if kind != 0 {
            let canvas = self.all.get(&id)?;
            self.saw_secret |= self.secret.contains(&id);
            let name = format!("canvas:{id}");
            let was = ready.get(&name);
            if let Some((_, p)) = was.filter(|w| w.0 == canvas.version as usize) {
                return Some(p.clone());
            }
            let p = Arc::new(canvas.pixels().clone());
            ready.insert(name, (canvas.version as usize, p.clone()));
            return Some(p);
        }
        let album = self.album.as_mut()?;
        self.saw_secret |= !(album.own)(name);
        if let Some(from) = album.pictures.raster(name) {
            let mark = Arc::as_ptr(&from) as usize;
            if let Some((_, p)) = ready.get(name).filter(|w| w.0 == mark) {
                return Some(p.clone());
            }
            let p = prism_canvas::picture(from.width, from.height, &from.pixels)?;
            let p = Arc::new(p);
            ready.insert(name.into(), (mark, p.clone()));
            return Some(p);
        }
        if let Some((_, p)) = ready.get(name) {
            return Some(p.clone());
        }
        let (shapes, size) = album.pictures.shapes(name)?;
        let p = Arc::new(prism_canvas::shapes(
            size,
            &shapes.iter().map(outline).collect::<Vec<_>>(),
        )?);
        ready.insert(name.into(), (0, p.clone()));
        Some(p)
    }

    fn line(&mut self, font: &str, text: &str, rtl: bool) -> Option<Line> {
        self.inks.line(&font_of(font)?, text, rtl)
    }
}

/// A shape of an SVG picture, as prism-canvas takes it.
fn outline(o: &prism_paint::Outline) -> prism_canvas::Drawing {
    use prism_paint::Seg;
    let mut path = Outliner::new();
    for s in &o.segs {
        match *s {
            Seg::Move([x, y]) => path.move_to(x, y),
            Seg::Line([x, y]) => path.line_to(x, y),
            Seg::Quad([a, b], [x, y]) => path.quad_to(a, b, x, y),
            Seg::Cubic([a, b], [c, d], [x, y]) => path.cubic_to(a, b, c, d, x, y),
            Seg::Close => path.close(),
        }
    }
    prism_canvas::Drawing {
        path: path.finish(),
        even_odd: o.even_odd,
        stroke: o.stroke,
        round: o.round,
        color: o.color,
    }
}

impl Inks {
    fn line(&mut self, font: &Font, text: &str, rtl: bool) -> Option<Line> {
        let run = Run {
            range: 0..text.len(),
            font: font.clone(),
            letter_spacing: 0.0,
            word_spacing: 0.0,
            break_all: false,
            keep_all: false,
        };
        let shaped = self.shaper.shape(text, &[run], rtl);
        let metrics = self.shaper.metrics(font);
        let mut path = Outliner::new();
        let mut x = 0.0;
        // Pieces come in the order of the text; stretches that run the other
        // way are drawn from their end.
        let mut order: Vec<usize> = (0..shaped.pieces.len()).collect();
        let level = |i: usize| shaped.pieces[i].level;
        let most = order.iter().map(|&i| level(i)).max().unwrap_or(0);
        for least in (1..=most).rev() {
            let mut i = 0;
            while i < order.len() {
                let mut end = i;
                while end < order.len() && level(order[end]) >= least {
                    end += 1;
                }
                order[i..end].reverse();
                i = end + 1;
            }
        }
        for i in order {
            let piece = &shaped.pieces[i];
            for g in &shaped.glyphs[piece.glyphs.start as usize..piece.glyphs.end as usize] {
                let face = shaped.fonts.get(g.font as usize).copied().unwrap_or(0);
                if self.outlines.len() > 20_000 {
                    self.outlines.clear();
                }
                let shaper = &self.shaper;
                let edges = self.outlines.entry((face, g.id)).or_insert_with(|| {
                    let mut edges = Vec::new();
                    let there = shaper.outline(face, g.id, &mut |e| edges.push(e));
                    there.then(|| Arc::new(edges))
                });
                if let Some(edges) = edges {
                    let (dx, dy, s) = (x + g.x_offset, g.y_offset, font.size);
                    let at = |[x, y]: [f32; 2]| [x * s + dx, y * s + dy];
                    for e in edges.iter() {
                        match *e {
                            Edge::Move(p) => path.move_to(at(p)[0], at(p)[1]),
                            Edge::Line(p) => path.line_to(at(p)[0], at(p)[1]),
                            Edge::Quad(a, p) => {
                                let (a, p) = (at(a), at(p));
                                path.quad_to(a[0], a[1], p[0], p[1]);
                            }
                            Edge::Cubic(a, b, p) => {
                                let (a, b, p) = (at(a), at(b), at(p));
                                path.cubic_to(a[0], a[1], b[0], b[1], p[0], p[1]);
                            }
                            Edge::Close => path.close(),
                        }
                    }
                }
                x += g.advance;
            }
        }
        Some(Line {
            path: path.finish(),
            width: x,
            ascent: metrics.ascent,
            descent: metrics.descent,
        })
    }
}

/// Reads a font as the `font` property writes it: what comes before the
/// size may be left out.
fn font_of(text: &str) -> Option<Font> {
    let mut font = Font {
        families: Arc::from([]),
        size: 0.0,
        weight: 400.0,
        italic: false,
        axes: None,
    };
    let mut rest = text.trim();
    loop {
        let end = rest.find(char::is_whitespace)?;
        let (word, after) = rest.split_at(end);
        rest = after.trim_start();
        match word.to_ascii_lowercase().as_str() {
            "italic" | "oblique" => font.italic = true,
            "bold" | "bolder" => font.weight = 700.0,
            "lighter" => font.weight = 100.0,
            "normal" | "small-caps" | "condensed" | "expanded" | "semi-condensed"
            | "extra-condensed" | "ultra-condensed" | "semi-expanded" | "extra-expanded"
            | "ultra-expanded" => {}
            w => {
                if let Ok(n) = w.parse::<f32>() {
                    font.weight = n.clamp(1.0, 1000.0);
                    continue;
                }
                font.size = size_of(w.split('/').next()?)?;
                // A height of the line, with spaces around its slash.
                if let Some(after) = rest.strip_prefix('/') {
                    let after = after.trim_start();
                    rest = after[after.find(char::is_whitespace)?..].trim_start();
                }
                break;
            }
        }
    }
    let families = rest.split(',').map(|f| {
        let f = f.trim();
        let bare = f.trim_matches(['"', '\'']);
        let generic = GENERIC_FAMILIES
            .iter()
            .position(|g| g.eq_ignore_ascii_case(f));
        (!bare.is_empty()).then(|| match generic {
            Some(i) => Family::Generic(i as u8),
            None => Family::Named(bare.into()),
        })
    });
    font.families = families.collect::<Option<Vec<_>>>()?.into();
    Some(font)
}

fn size_of(word: &str) -> Option<f32> {
    let named = [
        ("xx-small", 9.0),
        ("x-small", 10.0),
        ("small", 13.0),
        ("medium", 16.0),
        ("large", 18.0),
        ("x-large", 24.0),
        ("xx-large", 32.0),
        ("larger", 12.0),
        ("smaller", 8.3),
    ];
    if let Some((_, n)) = named.iter().find(|n| n.0 == word) {
        return Some(*n);
    }
    let end = word.find(|c: char| !(c.is_ascii_digit() || ".+-".contains(c)))?;
    let n: f32 = word[..end].parse().ok()?;
    let by = match &word[end..] {
        "px" => 1.0,
        "pt" => 4.0 / 3.0,
        "pc" | "rem" => 16.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 9.6 / 2.54,
        "em" => 10.0,
        "%" => 0.1,
        _ => return None,
    };
    (n >= 0.0).then_some(n * by)
}

impl Canvases {
    pub fn new(shaper: Arc<dyn Shaper>) -> Canvases {
        Canvases {
            all: HashMap::new(),
            secret: HashSet::new(),
            drawn: HashSet::new(),
            shows: HashMap::new(),
            #[cfg(feature = "webgl")]
            glasses: HashMap::new(),
            inks: Inks {
                shaper,
                ready: HashMap::new(),
                outlines: HashMap::new(),
            },
        }
    }

    /// Text is drawn with this from here on.
    pub fn set_shaper(&mut self, shaper: Arc<dyn Shaper>) {
        self.inks.shaper = shaper;
        self.inks.outlines.clear();
    }

    /// Those of a page are gone with it.
    pub fn clear(&mut self) {
        self.all.clear();
        self.secret.clear();
        self.drawn.clear();
        self.shows.clear();
        #[cfg(feature = "webgl")]
        self.glasses.clear();
        self.inks.ready.clear();
    }

    /// Takes out a canvas to draw on, or makes it.
    fn take(&mut self, id: u32) -> Canvas {
        self.all.remove(&id).unwrap_or_else(|| Canvas::new(1, 1))
    }

    pub fn draw(&mut self, id: u32, ops: &[f64], texts: &[String], album: Option<Album>) {
        let mut canvas = self.take(id);
        // A canvas may not be made if there are too many pixels already.
        let sizes = self.all.values().map(Canvas::size);
        let pixels: u64 = sizes.map(|[w, h]| u64::from(w) * u64::from(h)).sum();
        if pixels <= MOST {
            let mut around = Around {
                all: &self.all,
                secret: &self.secret,
                inks: &mut self.inks,
                album,
                saw_secret: false,
            };
            canvas.run(id, ops, texts, &mut around);
            if around.saw_secret {
                self.secret.insert(id);
            } else if ops.first() == Some(&2.0) {
                // It was made anew.
                self.secret.remove(&id);
            }
        }
        self.all.insert(id, canvas);
        self.changed(id);
    }

    /// Something was drawn on this one.
    fn changed(&mut self, id: u32) {
        if id < LOOSE {
            self.drawn.insert(id);
        } else if !self.shows.is_empty() {
            let on = self.shows.iter().filter(|(_, by)| **by == id);
            self.drawn.extend(on.map(|(node, _)| *node));
        }
    }

    /// The picture a canvas shows from now on.
    pub fn picture(&mut self, id: u32) -> Option<Picture> {
        let id = *self.shows.get(&id).unwrap_or(&id);
        #[cfg(feature = "webgl")]
        if let Some(glass) = self.glasses.get_mut(&id) {
            glass.presented();
        }
        self.look(id)
    }

    /// The picture on a canvas.
    fn look(&mut self, id: u32) -> Option<Picture> {
        #[cfg(feature = "webgl")]
        if let Some(glass) = self.glasses.get_mut(&id) {
            return glass.picture().cloned();
        }
        let canvas = self.all.get(&id)?;
        let [width, height] = canvas.size();
        Some(Picture {
            width,
            height,
            pixels: canvas.plain(),
        })
    }

    /// A call of WebGL on a canvas. A picture it may not read gives the text
    /// `secret`.
    #[cfg(feature = "webgl")]
    pub fn gl(
        &mut self,
        id: u32,
        op: u32,
        n: &[f64],
        text: &str,
        data: &[u8],
        album: Option<Album>,
    ) -> prism_js::Given {
        use prism_js::Given;
        if op == crate::glass::PICTURE {
            let went = self.texture(id, n, text, data, album);
            return match went {
                Some(false) => Given::Text("secret".into()),
                _ => Given::Nothing,
            };
        }
        let Some(glass) = self.glasses.get_mut(&id) else {
            return Given::Nothing;
        };
        let was = glass.is_fresh();
        let given = glass.call(op, n, text, data);
        if !was && glass.is_fresh() {
            self.changed(id);
        }
        given
    }

    /// Puts a picture in a texture. `n`: whether it is the whole texture;
    /// 1 if the picture is ready as it is, 2 if its colors are multiplied by
    /// the alpha besides; what kind of picture it is and its number, as for
    /// drawing; how large it is, if it comes as `data`; and the numbers of
    /// `texImage`. `false` if the page may not read it.
    #[cfg(feature = "webgl")]
    fn texture(
        &mut self,
        id: u32,
        n: &[f64],
        name: &str,
        data: &[u8],
        album: Option<Album>,
    ) -> Option<bool> {
        let (&[whole, ready, kind, from, w, h], rest) = n.split_first_chunk()?;
        let (from, whole) = (from as u32, whole != 0.0);
        let mut size = [w as u32, h as u32];
        let held: Arc<Picture>;
        let plain: Vec<u8>;
        let bytes = if !data.is_empty() {
            data
        } else if kind != 0.0 {
            if self.secret.contains(&from) {
                return Some(false);
            }
            self.settle(from);
            let canvas = self.all.get(&from)?;
            size = canvas.size();
            if ready == 2.0 {
                canvas.pixels().data()
            } else {
                plain = canvas.plain();
                &plain
            }
        } else {
            let album = album?;
            if !(album.own)(name) {
                return Some(false);
            }
            if let Some(p) = album.pictures.raster(name) {
                held = p;
                size = [held.width, held.height];
                &held.pixels
            } else {
                let mut around = Around {
                    all: &self.all,
                    secret: &self.secret,
                    inks: &mut self.inks,
                    album: Some(album),
                    saw_secret: false,
                };
                let p = around.picture(0, 0, name)?;
                size = [p.width(), p.height()];
                plain = prism_canvas::plain(p.data());
                &plain
            }
        };
        let glass = self.glasses.get_mut(&id)?;
        glass.gl.picture(whole, rest, ready != 0.0, size, bytes);
        Some(true)
    }

    /// What WebGL drew on a canvas goes where other canvases find it.
    #[cfg(feature = "webgl")]
    fn settle(&mut self, id: u32) {
        if let Some(glass) = self.glasses.get_mut(&id) {
            glass.settle(self.all.entry(id).or_insert_with(|| Canvas::new(1, 1)));
        }
    }

    /// What `lib/page/webgl.js` asks: `None` if there is no such thing here.
    #[cfg(feature = "webgl")]
    fn glass(&mut self, what: &str, id: u32, n: &[u32]) -> Option<String> {
        match (what, n) {
            ("glnames", _) => return Some(crate::glass::names()),
            ("gl", &[w, h, wishes]) => {
                if self.glasses.len() >= crate::glass::MOST {
                    return Some("full".into());
                }
                let glass = crate::glass::Glass::new([w, h], wishes)?;
                self.glasses.insert(id, glass);
                self.changed(id);
            }
            ("glsize", &[w, h]) => {
                self.glasses.get_mut(&id)?.gl.resize([w, h])?;
                self.changed(id);
            }
            ("glsettle", _) => self.settle(id),
            ("glfree", _) => {
                self.glasses.remove(&id);
            }
            _ => return None,
        }
        Some(String::new())
    }

    /// Puts a whole picture on a canvas.
    pub fn put(&mut self, id: u32, w: u32, h: u32, bytes: &[u8]) {
        let mut canvas = Canvas::new(w, h);
        canvas.write(bytes, w, h, 0, 0, [0, 0, w as i32, h as i32]);
        self.all.insert(id, canvas);
        self.changed(id);
    }

    /// Puts what a worker drew on the element `node`.
    #[cfg(feature = "net")]
    pub fn put_picture(&mut self, node: u32, p: &Picture) {
        self.shows.remove(&node);
        self.put(node, p.width, p.height, &p.pixels);
    }

    /// What `lib/page/canvas.js` asks by name with text for text.
    pub fn say(&mut self, what: &str, text: &str) -> Option<String> {
        match what {
            "color" => {
                let black = Color::Rgba([0, 0, 0, 255]);
                let c = Color::read(text, black)?;
                let [r, g, b, a] = prism_paint::rgba(&prism_css::Value::Color(c));
                let css = match a {
                    255 => format!("#{r:02x}{g:02x}{b:02x}"),
                    _ => Color::Rgba([r, g, b, a]).to_css(),
                };
                Some(format!("{css}|{}", u32::from_be_bytes([r, g, b, a])))
            }
            // As written, if it can be read.
            "font" => {
                font_of(text)?;
                Some(text.split_whitespace().collect::<Vec<_>>().join(" "))
            }
            "measure" => {
                let mut parts = text.splitn(3, '\n');
                let (font, rtl, words) = (parts.next()?, parts.next()?, parts.next()?);
                let line = self.inks.line(&font_of(font)?, words, rtl == "1")?;
                let b = line.path.as_ref().map(|p| p.bounds());
                let b = b.map_or([0.0; 4], |b| [b.left(), b.top(), b.right(), b.bottom()]);
                let [l, t, r, d] = b;
                let (w, up, down) = (line.width, line.ascent, line.descent);
                Some(format!("{w} {up} {down} {l} {t} {r} {d}"))
            }
            _ => None,
        }
    }

    /// The same with bytes. `None` for what it does not know or may not do.
    pub fn work(&mut self, what: &str, text: &str, body: &[u8]) -> Option<(String, Vec<u8>)> {
        match what {
            // A font a script brings along.
            "font" => {
                let face = prism_css::FontFace::parse(text)?;
                let went = self.inks.shaper.add_font(face, body);
                return went.then(Default::default);
            }
            // Whether a font is here for a text, which then is asked for.
            "fonthere" => {
                let (font, text) = text.split_once('\n')?;
                let here = self.inks.shaper.font_is_here(&font_of(font)?, text);
                return here.then(Default::default);
            }
            "fontsbusy" => return self.inks.shaper.fonts_busy().then(Default::default),
            _ => {}
        }
        let mut words = text.split(' ');
        let id: u32 = words.next()?.parse().ok()?;
        let none = || Some((String::new(), Vec::new()));
        #[cfg(feature = "webgl")]
        if what.starts_with("gl") {
            let n: Vec<u32> = words.filter_map(|w| w.parse().ok()).collect();
            return self.glass(what, id, &n).map(|text| (text, Vec::new()));
        }
        match what {
            "hit" => {
                let mut n = words.map(|w| w.parse::<f32>().unwrap_or(f32::NAN));
                let [x, y, odd, line] = [n.next()?, n.next()?, n.next()?, n.next()?];
                let hit = self.all.get(&id)?.hit(x, y, odd != 0.0, line != 0.0);
                Some((u8::from(hit).to_string(), Vec::new()))
            }
            "pixels" => {
                let n: Vec<i32> = words.filter_map(|w| w.parse().ok()).collect();
                let &[x, y, w, h] = &n[..] else { return None };
                let fits = w > 0 && h > 0 && w as u64 * h as u64 <= prism_canvas::MOST;
                if !fits || self.secret.contains(&id) {
                    return None;
                }
                let canvas = self.all.get(&id)?;
                Some((String::new(), canvas.read(x, y, w as u32, h as u32)))
            }
            "putpixels" => {
                let n: Vec<i32> = words.map(|w| w.parse().unwrap_or(0)).collect();
                let &[w, h, x, y, px, py, pw, ph] = &n[..] else {
                    return None;
                };
                let canvas = self.all.get_mut(&id)?;
                canvas.write(
                    body,
                    w.max(0) as u32,
                    h.max(0) as u32,
                    x,
                    y,
                    [px, py, pw, ph],
                );
                self.changed(id);
                none()
            }
            "encode" | "dataurl" => {
                if self.secret.contains(&id) {
                    return None;
                }
                let png = png(&self.look(id)?)?;
                Some(match what {
                    "encode" => ("image/png".into(), png),
                    _ => (
                        format!("data:image/png;base64,{}", base64(&png)),
                        Vec::new(),
                    ),
                })
            }
            #[cfg(feature = "net")]
            "decode" => {
                let p = crate::load::decode_any(body)?;
                self.put(id, p.width, p.height, &p.pixels);
                Some((format!("{} {}", p.width, p.height), Vec::new()))
            }
            "shows" => {
                self.shows.insert(words.next()?.parse().ok()?, id);
                none()
            }
            "free" => {
                self.all.remove(&id);
                #[cfg(feature = "webgl")]
                self.glasses.remove(&id);
                self.inks.ready.remove(&format!("canvas:{id}"));
                none()
            }
            _ => None,
        }
    }
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for part in bytes.chunks(3) {
        let n = part.iter().fold(0u32, |n, &b| n << 8 | u32::from(b)) << (8 * (3 - part.len()));
        for i in 0..4 {
            match i <= part.len() {
                true => out.push(LETTERS[(n >> (18 - 6 * i)) as usize & 63] as char),
                false => out.push('='),
            }
        }
    }
    out
}

/// A picture as a PNG file.
fn png(p: &Picture) -> Option<Vec<u8>> {
    let row = p.width as usize * 4;
    let mut lines = Vec::with_capacity(p.pixels.len() + p.height as usize);
    for line in p.pixels.chunks_exact(row) {
        // Each line as what it adds to the pixel before.
        lines.push(1);
        lines.extend_from_slice(&line[..4]);
        lines.extend(line[4..].iter().zip(line).map(|(a, b)| a.wrapping_sub(*b)));
    }
    let data = zlib(&lines)?;
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut part = |name: &[u8; 4], data: &[u8]| {
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(name);
        out.extend(data);
        let crc = name.iter().chain(data).fold(!0u32, |mut c, &b| {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = c >> 1 ^ if c & 1 == 1 { 0xedb8_8320 } else { 0 };
            }
            c
        });
        out.extend((!crc).to_be_bytes());
    };
    let mut head = [p.width.to_be_bytes(), p.height.to_be_bytes()].concat();
    head.extend([8, 6, 0, 0, 0]);
    part(b"IHDR", &head);
    part(b"IDAT", &data);
    part(b"IEND", &[]);
    Some(out)
}

#[cfg(feature = "net")]
fn zlib(bytes: &[u8]) -> Option<Vec<u8>> {
    prism_net::squeeze("deflate", true, bytes)
}

#[cfg(not(feature = "net"))]
fn zlib(_: &[u8]) -> Option<Vec<u8>> {
    None
}
