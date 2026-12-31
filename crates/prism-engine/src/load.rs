// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Opening a page by its address: the page, then the style sheets and
//! scripts it needs before it can show, then its pictures.
//!
//! The files of each step are asked for together, so a page waits for its
//! slowest sheet and not for the sum of all of them. Sheets that import
//! others take another round for each level.

use crate::Engine;
use prism_css::FontFace;
use prism_dom::{Dom, NodeId, NodeKind};
use prism_image::Picture;
use prism_layout::{FontNews, Shaper};
use prism_net::{Fetcher, Rank, Resource, Url, resolve, text};
use prism_paint::Ready;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

/// How deep style sheets may import each other.
const IMPORT_LEVELS: usize = 5;
/// The most files a page may ask for in one step.
const MAX_FILES: usize = 400;
/// Threads that fetch and decode a page's pictures.
const PICTURE_LANES: usize = 12;
/// Threads that fetch scripts, and read them.
const LANES: usize = 12;

impl Engine {
    /// Opens the page at `url`: fetches it with the style sheets and
    /// scripts it names, and runs its scripts. Its pictures come later (see
    /// [`Engine::load_pictures`]), so the page can show without them. When
    /// it cannot be fetched, the page that was open stays, and the reason
    /// is given.
    pub fn open(&mut self, net: &Fetcher, url: &Url) -> Result<(), String> {
        let mut page = net.get(url)?;
        if page.url.fragment().is_none() {
            page.url.set_fragment(url.fragment());
        }
        self.show(net, &page);
        Ok(())
    }

    /// Opens a page that was fetched already.
    pub fn show(&mut self, net: &Fetcher, page: &Resource) {
        self.begin(net, page);
        self.finish();
    }

    /// The first half of [`Engine::show`]: the page as it was sent, with its
    /// style, before any of its scripts ran. Returns whether there is
    /// something on it to look at while those come. [`Engine::finish`] must
    /// follow.
    pub fn begin(&mut self, net: &Fetcher, page: &Resource) -> bool {
        let html = as_html(page);
        self.start(&html, Some((&net.for_page(page), page.url.clone())));
        self.pending.is_some() && !self.is_empty()
    }

    /// Whether PRISM can show a file; one it cannot is for saving.
    pub fn can_show(file: &Resource) -> bool {
        let mime = file.mime.as_str();
        file.save_as.is_none()
            && (matches!(
                mime,
                "" | "application/xhtml+xml" | "application/javascript"
            ) || mime.starts_with("text/")
                || mime.starts_with("image/")
                || mime.ends_with("json")
                || mime.ends_with("xml"))
    }

    /// Fetches the pictures the page shows that have not come yet, and waits
    /// for them all. Returns whether any did, so the page should be drawn
    /// again.
    pub fn load_pictures(&mut self, net: &Fetcher) -> bool {
        let Some(mut coming) = self.fetch_pictures(net) else {
            return false;
        };
        while !coming.done() {
            self.take_pictures(&mut coming, Duration::from_secs(1));
        }
        true
    }

    /// Starts to fetch the pictures the page shows that have not come yet,
    /// if there are any. They are fetched and decoded on threads of their
    /// own, those nearest the top first; [`Engine::take_pictures`] puts them
    /// in the page as they come.
    pub fn fetch_pictures(&mut self, net: &Fetcher) -> Option<Coming> {
        let mut doc = self.doc.borrow_mut();
        let base = doc.base.clone()?;
        let net = doc.web.as_ref().map_or(net, |web| &web.net).clone();
        doc.lay_out();
        let fonts = doc.shaper.wanted_fonts().into_iter();
        let mut first: Vec<Want> = fonts.map(|f| Want::font(f, &base)).collect();
        // Backgrounds are only missed where the page draws them, and have
        // no place of their own here.
        let mut wanted: Vec<(f32, String)> = (doc.pictures.take_missing().into_iter())
            .map(|name| (0.0, name))
            .collect();
        let place = |n| doc.page.as_ref()?.rect(n);
        for (n, name) in doc.images() {
            wanted.push((place(n).map_or(f32::MAX, |r| r[1]), name));
        }
        let loose = std::mem::take(&mut doc.around.loose);
        wanted.extend(loose.into_iter().map(|name| (f32::MAX, name)));
        wanted.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut seen = HashSet::new();
        let pictures = (wanted.into_iter())
            .filter(|(_, name)| !doc.pictures.knows(name) && seen.insert(name.clone()))
            .filter_map(|(_, name)| Some((resolve(&base, &name)?, name)))
            .map(|(url, name)| Want::Picture(name, url));
        // Fonts change every line, so they come first.
        first.extend(pictures.take(MAX_FILES));
        let wanted = first;
        if wanted.is_empty() {
            return None;
        }
        let (tx, pictures) = channel();
        let work = Arc::new(Work {
            left: AtomicUsize::new(0),
            wanted,
            stopped: AtomicBool::new(false),
        });
        for _ in 0..PICTURE_LANES.min(work.wanted.len()) {
            let (work, net, tx) = (work.clone(), net.clone(), tx.clone());
            let shaper = doc.shaper.clone();
            // Without the thread the others do its part; without any of
            // them the channel closes, and the page keeps its gaps.
            let _ = std::thread::Builder::new()
                .name("pictures".into())
                .spawn(move || work.run(&net, &*shaper, &tx));
        }
        Some(Coming {
            pictures,
            work,
            open: true,
        })
    }

    /// Puts the pictures that have come into the page, waiting up to `wait`
    /// for the first. Returns whether any did.
    pub fn take_pictures(&mut self, coming: &mut Coming, wait: Duration) -> bool {
        let any = self.put_pictures(coming, wait);
        if let Some(script) = self.script.as_mut().filter(|_| any) {
            script.tell("pictures", 0.0);
            script.tell("fonts", 0.0);
        }
        any
    }

    fn put_pictures(&mut self, coming: &mut Coming, wait: Duration) -> bool {
        let mut any = false;
        let mut next = coming.pictures.recv_timeout(wait);
        loop {
            match next {
                Ok(came) => {
                    let mut doc = self.doc.borrow_mut();
                    match came {
                        Came::Picture(name, picture) => doc.pictures.put(&name, picture),
                        // From here on text has it, so the page is laid out
                        // again before anybody measures it.
                        Came::Font(face, font) => doc.shaper.font_came(&face, font),
                    }
                    doc.page = None;
                    any = true;
                }
                Err(RecvTimeoutError::Timeout) => return any,
                Err(RecvTimeoutError::Disconnected) => {
                    coming.open = false;
                    return any;
                }
            }
            next = coming.pictures.recv_timeout(Duration::ZERO);
        }
    }

    /// The address of the open page, if it was opened by one.
    pub fn url(&self) -> Option<Url> {
        self.doc.borrow().url.clone()
    }

    /// How far down the page the part named `name` (`#name` in a link) is.
    pub fn part_at(&mut self, name: &str) -> Option<f32> {
        let mut doc = self.doc.borrow_mut();
        doc.lay_out();
        let name = percent_encoding::percent_decode_str(name).decode_utf8_lossy();
        let node = doc.dom.element_by_id(&name)?;
        Some(doc.page.as_ref()?.rect(node)?[1])
    }

    /// The page's title.
    pub fn title(&self) -> Option<String> {
        let doc = self.doc.borrow();
        let title = prism_css::select(&doc.dom, "head > title")
            .first()
            .copied()?;
        let text = doc.dom.text_content(title);
        let words: Vec<&str> = text.split_ascii_whitespace().collect();
        Some(words.join(" ")).filter(|t| !t.is_empty())
    }

    /// The whole address of a link on this page, if the page may lead
    /// there.
    pub fn resolve(&self, link: &str) -> Option<Url> {
        resolve(self.doc.borrow().base.as_ref()?, link)
    }
}

/// Pictures on their way to a page. Letting go of it stops the fetching.
pub struct Coming {
    pictures: Receiver<Came>,
    work: Arc<Work>,
    open: bool,
}

impl Coming {
    /// Whether all of them have come and been taken.
    pub fn done(&self) -> bool {
        !self.open
    }
}

impl Drop for Coming {
    fn drop(&mut self) {
        self.work.stopped.store(true, Ordering::Relaxed);
    }
}

/// Something that came for a page that shows.
enum Came {
    /// A picture, by the name the page has for it.
    Picture(String, Ready),
    /// A font, as the page's shaper read it, if it is one.
    Font(Arc<FontFace>, Option<u32>),
}

/// Something to fetch for a page that shows.
enum Want {
    Picture(String, Url),
    /// A font, and where it may be.
    Font(Arc<FontFace>, Vec<Url>),
}

impl Want {
    fn font(font: FontNews, base: &Url) -> Want {
        let urls = font.urls.iter().filter_map(|u| part(base, u));
        Want::Font(font.face, urls.collect())
    }

    fn get(&self, net: &Fetcher, shaper: &dyn Shaper) -> Came {
        match self {
            Want::Picture(name, url) => {
                // One that did not come is remembered too, and not asked
                // again.
                let (got, part) = (net.get_for_page(url), url.fragment().unwrap_or(""));
                let ready =
                    got.map_or_else(Ready::broken, |got| ready(&got.bytes, &got.mime, part));
                Came::Picture(name.clone(), ready)
            }
            Want::Font(face, urls) => {
                let mut files = urls.iter().filter_map(|url| net.get_for_page(url));
                let font = files.find_map(|f| shaper.read_font(&f.bytes));
                Came::Font(face.clone(), font)
            }
        }
    }
}

/// Whether the page itself asks that others do not hear who asks for its
/// parts.
pub(crate) fn is_quiet(dom: &Dom) -> bool {
    let all = prism_css::select(dom, "meta[name=referrer i]");
    let mut policies = all.iter().filter_map(|&n| dom.attr(n, "content"));
    policies.any(prism_net::is_quiet)
}

/// Where a file of a page is; a `data:` address holds it itself.
fn part(base: &Url, link: &str) -> Option<Url> {
    let own = Url::parse(link.trim())
        .ok()
        .filter(|u| u.scheme() == "data");
    own.or_else(|| resolve(base, link))
}

/// The pictures to fetch, shared by the threads that do.
struct Work {
    wanted: Vec<Want>,
    /// The first one nobody has taken.
    left: AtomicUsize,
    stopped: AtomicBool,
}

impl Work {
    fn run(&self, net: &Fetcher, shaper: &dyn Shaper, tx: &Sender<Came>) {
        while !self.stopped.load(Ordering::Relaxed) {
            let i = self.left.fetch_add(1, Ordering::Relaxed);
            let Some(want) = self.wanted.get(i) else {
                return;
            };
            if tx.send(want.get(net, shaper)).is_err() {
                return;
            }
        }
    }
}

/// The files a page needs before it can show, fetched for it.
pub(crate) struct Files {
    /// Where the page's links start from.
    pub base: Url,
    pub scripts: Scripts,
}

/// The page's script files, on their way.
pub(crate) struct Scripts {
    asked: Vec<String>,
    coming: Receiver<(usize, Option<String>)>,
    /// Those that came, by the `src` they are named with; `None` for one
    /// that could not be had.
    came: HashMap<String, Option<String>>,
}

impl Scripts {
    /// The script named `src`, once it is here.
    pub fn get(&mut self, src: &str) -> Option<String> {
        while !self.came.contains_key(src) && self.one_more() {}
        self.came.get(src)?.clone()
    }

    /// Which of `these` to run next: the first that is here, once one is.
    pub fn first_of(&mut self, these: &[&str]) -> usize {
        loop {
            let here = these.iter().position(|src| self.came.contains_key(*src));
            if here.is_some() || !self.one_more() {
                return here.unwrap_or(0);
            }
        }
    }

    /// Waits for one more; `false` if no more will come.
    fn one_more(&mut self) -> bool {
        let Ok((i, text)) = self.coming.recv() else {
            return false;
        };
        self.came.insert(self.asked[i].clone(), text);
        true
    }

    /// Starts to fetch them. Each is read by the script engine right where it
    /// arrives, while the page goes on.
    fn fetch(net: &Fetcher, scripts: Vec<(String, Url)>) -> Scripts {
        let (asked, from): (Vec<String>, Vec<Url>) = scripts.into_iter().unzip();
        let (tx, coming) = channel();
        let work = Arc::new((from, AtomicUsize::new(0)));
        for _ in 0..work.0.len().min(LANES) {
            let (net, work, tx) = (net.clone(), work.clone(), tx.clone());
            let lane = move || {
                while let i = work.1.fetch_add(1, Ordering::Relaxed)
                    && let Some(url) = work.0.get(i)
                {
                    let Some(file) = net.get_as(url, Rank::Script) else {
                        if tx.send((i, None)).is_err() {
                            return;
                        }
                        continue;
                    };
                    let source = text(&file.bytes, file.charset.as_deref());
                    #[cfg(feature = "js")]
                    let ahead = prism_js::ready::Ahead::new(&source, false);
                    if tx.send((i, Some(source))).is_err() {
                        return;
                    }
                    #[cfg(feature = "js")]
                    if let Some(ahead) = ahead {
                        ahead.read();
                    }
                }
            };
            let thread = std::thread::Builder::new().name("scripts".into());
            // The script engine needs room to read deep programs.
            let _ = thread.stack_size(16 << 20).spawn(lane);
        }
        Scripts {
            asked,
            coming,
            came: HashMap::new(),
        }
    }
}

impl Files {
    /// Fetches the style sheets and scripts of `dom`, a page that came from
    /// `url`. The sheets go into the page.
    pub fn fetch(dom: &mut Dom, net: &Fetcher, url: &Url) -> Files {
        let base = base_of(dom, url);
        let mut sheets: Vec<(NodeId, Url)> = Vec::new();
        let mut inline: Vec<NodeId> = Vec::new();
        let mut scripts: Vec<(String, Url)> = Vec::new();
        #[cfg(feature = "js")]
        let mut own = Vec::new();
        for n in dom.descendants(Dom::ROOT) {
            if dom.kind(n) != NodeKind::Element {
                continue;
            }
            match dom.name(n) {
                "link" if is_sheet(dom, n) => {
                    let href = dom.attr(n, "href").unwrap_or("");
                    if let Some(url) = part(&base, href).filter(|_| !href.trim().is_empty()) {
                        sheets.push((n, url));
                    }
                }
                "style" if dom.text_content(n).contains("@import") => inline.push(n),
                "script" if dom.scripting() && is_classic(dom, n) => {
                    let src = dom.attr(n, "src");
                    if let Some(url) = src.and_then(|src| part(&base, src)) {
                        scripts.push((src.unwrap_or("").to_owned(), url));
                    }
                    #[cfg(feature = "js")]
                    if src.is_none() {
                        own.extend(prism_js::ready::Ahead::new(&dom.text_content(n), false));
                    }
                }
                _ => {}
            }
        }
        #[cfg(feature = "js")]
        if !own.is_empty() {
            let read = || own.into_iter().for_each(prism_js::ready::Ahead::read);
            let thread = std::thread::Builder::new().name("scripts".into());
            let _ = thread.stack_size(16 << 20).spawn(read);
        }
        sheets.truncate(MAX_FILES);
        scripts.truncate(MAX_FILES);
        // The scripts come at the same time, but nothing waits for them yet.
        let scripts = Scripts::fetch(net, scripts);
        let first: Vec<Url> = sheets.iter().map(|s| s.1.clone()).collect();
        let got = net.get_all(&first, Rank::Sheet);
        let mut css = Sheets::default();
        for ((_, url), file) in sheets.iter().zip(got) {
            css.add(url, file);
        }
        let own: Vec<(NodeId, String)> = inline
            .into_iter()
            .map(|n| (n, dom.text_content(n)))
            .collect();
        css.fetch_imports(net, &base, own.iter().map(|o| o.1.as_str()));
        for (n, url) in sheets {
            let whole = css.whole(&url, 0);
            dom.set_loaded(n, &whole);
        }
        for (n, own) in own {
            let whole = css.with_imports(&own, &base, 0);
            dom.set_loaded(n, &whole);
        }
        Files { base, scripts }
    }
}

/// Whether a `<script>` is one that is fetched before the page shows.
/// Modules fetch theirs themselves, and with what they need.
fn is_classic(dom: &Dom, n: NodeId) -> bool {
    let kind = dom.attr(n, "type").unwrap_or("").trim();
    dom.attr(n, "nomodule").is_none()
        && crate::JS_TYPES.iter().any(|t| t.eq_ignore_ascii_case(kind))
}

/// A style sheet that came from `from`, with what it imports written in
/// place and every address in it made whole.
pub(crate) fn sheet(net: &Fetcher, from: &Url, css: &str) -> String {
    let mut all = Sheets::default();
    all.0
        .insert(from.to_string(), (from.clone(), whole_urls(css, from)));
    if css.contains("@import") {
        all.fetch_imports(net, from, std::iter::empty());
    }
    all.whole(from, 0)
}

/// Where relative links on the page start from: its address, or what its
/// first `<base href>` says.
fn base_of(dom: &Dom, url: &Url) -> Url {
    prism_css::select(dom, "base[href]")
        .first()
        .and_then(|&n| resolve(url, dom.attr(n, "href")?))
        .unwrap_or_else(|| url.clone())
}

/// Whether a `<link>` is a style sheet that is in use.
fn is_sheet(dom: &Dom, link: NodeId) -> bool {
    let rel = dom.attr(link, "rel").unwrap_or("");
    let has = |word: &str| {
        rel.split_ascii_whitespace()
            .any(|w| w.eq_ignore_ascii_case(word))
    };
    let css = dom.attr(link, "type").unwrap_or("").trim();
    has("stylesheet")
        && !has("alternate")
        && dom.attr(link, "disabled").is_none()
        && (css.is_empty() || css.eq_ignore_ascii_case("text/css"))
}

/// Style sheets by address, with the addresses inside them made whole.
#[derive(Default)]
struct Sheets(HashMap<String, (Url, String)>);

impl Sheets {
    fn add(&mut self, url: &Url, file: Option<Resource>) {
        let (base, css) = match file {
            // Servers name CSS as such; anything else is a mistake, like
            // a "not found" page sent in its place.
            Some(f) if f.mime.is_empty() || f.mime == "text/css" => {
                let css = text(&f.bytes, f.charset.as_deref());
                (f.url, css)
            }
            _ => (url.clone(), String::new()),
        };
        let css = whole_urls(&css, &base);
        self.0.insert(url.to_string(), (base, css));
    }

    /// Fetches what the sheets here and the texts in `own` import, and what
    /// those import in turn.
    fn fetch_imports<'a>(&mut self, net: &Fetcher, base: &Url, own: impl Iterator<Item = &'a str>) {
        let named = |css: &str, base: &Url| -> Vec<Url> {
            let list = imports(css).0;
            list.iter().filter_map(|i| resolve(base, &i.url)).collect()
        };
        let mut next: Vec<Url> = own.flat_map(|css| named(css, base)).collect();
        next.extend(self.0.values().flat_map(|(base, css)| named(css, base)));
        for _ in 0..IMPORT_LEVELS {
            let mut seen = HashSet::new();
            next.retain(|u| !self.0.contains_key(u.as_str()) && seen.insert(u.clone()));
            next.truncate(MAX_FILES);
            if next.is_empty() {
                return;
            }
            let files = net.get_all(&next, Rank::Sheet);
            let mut deeper = Vec::new();
            for (url, file) in next.iter().zip(files) {
                self.add(url, file);
                let (base, css) = &self.0[url.as_str()];
                deeper.extend(named(css, base));
            }
            next = deeper;
        }
    }

    /// The sheet at `url` with what it imports written in place.
    fn whole(&self, url: &Url, level: usize) -> String {
        match self.0.get(url.as_str()) {
            Some((base, css)) => self.with_imports(css, base, level),
            None => String::new(),
        }
    }

    fn with_imports(&self, css: &str, base: &Url, level: usize) -> String {
        let (list, rest) = imports(css);
        let mut out = String::new();
        for import in list.iter().filter(|_| level < IMPORT_LEVELS) {
            let Some(url) = resolve(base, &import.url) else {
                continue;
            };
            let inner = self.whole(&url, level + 1);
            out.push_str(&match import.when.as_str() {
                "" => inner,
                when => format!("{when}{{{inner}}}"),
            });
            out.push('\n');
        }
        out.push_str(rest);
        out
    }
}

/// An `@import` rule: the sheet, and the rule its contents go inside.
struct Import {
    url: String,
    when: String,
}

/// The `@import` rules at the start of a sheet, and the rest of it.
fn imports(css: &str) -> (Vec<Import>, &str) {
    let mut list = Vec::new();
    let mut rest = css;
    loop {
        rest = rest.trim_start().trim_start_matches('\u{feff}');
        if let Some(note) = rest.strip_prefix("/*") {
            rest = note.split_once("*/").map_or("", |r| r.1);
            continue;
        }
        let start = |word: &str| {
            let head = rest.get(..word.len());
            head.is_some_and(|h| h.eq_ignore_ascii_case(word))
        };
        if start("@charset") {
            rest = rest.split_once(';').map_or("", |r| r.1);
            continue;
        }
        if !start("@import") {
            return (list, rest);
        }
        let rule = rest["@import".len()..].trim_start();
        let (url, after) = match rule.get(..4) {
            Some(u) if u.eq_ignore_ascii_case("url(") => {
                let (inside, after) = rule[4..].split_once(')').unwrap_or((&rule[4..], ""));
                (inside.trim().trim_matches(['"', '\'']), after)
            }
            _ => {
                let quote = rule.chars().next().filter(|c| matches!(c, '"' | '\''));
                quote
                    .and_then(|q| rule[1..].split_once(q))
                    .unwrap_or(("", rule))
            }
        };
        let (when, after) = after.split_once(';').unwrap_or((after, ""));
        list.push(Import {
            url: url.to_owned(),
            when: wrapper(when.trim()),
        });
        rest = after;
    }
}

/// The rule for what follows the address in an `@import`: a layer, or a
/// media query.
fn wrapper(when: &str) -> String {
    let lower = when.to_ascii_lowercase();
    if when.is_empty() || lower.contains("supports(") {
        return String::new();
    }
    if let Some(name) = lower
        .strip_prefix("layer(")
        .and_then(|r| r.split_once(')'))
        .filter(|(_, more)| more.trim().is_empty())
    {
        return format!("@layer {}", &when["layer(".len()..][..name.0.len()]);
    }
    match lower.as_str() {
        "layer" => "@layer".into(),
        _ => format!("@media {when}"),
    }
}

/// Where the first `end` in `css` is that no backslash escapes.
fn string_end(css: &str, end: char) -> Option<usize> {
    let mut escaped = false;
    css.char_indices().find_map(|(i, c)| {
        let found = c == end && !escaped;
        escaped = c == '\\' && !escaped;
        found.then_some(i)
    })
}

fn starts_with_data(link: &str) -> bool {
    link.get(..5)
        .is_some_and(|l| l.eq_ignore_ascii_case("data:"))
}

/// `css` with each `url(...)` in it made a whole address, as seen from
/// `base`, the sheet's own.
fn whole_urls(css: &str, base: &Url) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = rest.find("url(") {
        let (before, after) = rest.split_at(at + 4);
        out.push_str(before);
        let inner = after.trim_start();
        let quote = inner.chars().next().filter(|c| matches!(c, '"' | '\''));
        let (link, tail) = match quote {
            Some(q) => match string_end(&inner[1..], q) {
                Some(end) => (&inner[1..=end], &inner[end + 2..]),
                None => (inner, ""),
            },
            None => match string_end(inner, ')') {
                Some(end) => inner.split_at(end),
                None => (inner, ""),
            },
        };
        let whole = match link.trim() {
            "" => None,
            l if l.starts_with('#') || starts_with_data(l) => None,
            l => Some(resolve(base, l).map_or_else(|| l.to_owned(), String::from)),
        };
        let Some(link) = whole else {
            // One that is whole already stays letter for letter: it may
            // hold escapes and quotes that mean something only as written.
            let used = after.len() - tail.len();
            out.push_str(&after[..used]);
            rest = tail;
            continue;
        };
        let tail = tail.split_once(')').map_or("", |t| t.1);
        let q = quote.unwrap_or('"');
        out.push(q);
        out.push_str(&link);
        out.push(q);
        out.push(')');
        rest = tail;
    }
    out.push_str(rest);
    out
}

/// A page to show for a file of any kind.
fn as_html(file: &Resource) -> String {
    let escape = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;");
    if file.mime.starts_with("image/") {
        let from = file
            .url
            .as_str()
            .replace('&', "&amp;")
            .replace('"', "&quot;");
        return format!("<!DOCTYPE html><body style='margin:0'><img src=\"{from}\">");
    }
    let body = text(&file.bytes, file.charset.as_deref());
    match file.mime.as_str() {
        "" | "text/html" | "application/xhtml+xml" => body,
        m if m.starts_with("text/") || m.ends_with("json") || m.ends_with("xml") => {
            let body = escape(&body);
            format!("<!DOCTYPE html><pre style='white-space:pre-wrap'>{body}</pre>")
        }
        m => format!(
            "<!DOCTYPE html><p>PRISM cannot show this kind of file yet: {}</p>",
            escape(m)
        ),
    }
}

/// A picture file, read for the page. The same file is read once for all
/// pages that show it around the same time.
pub(crate) fn ready(bytes: &[u8], mime: &str, part: &str) -> Ready {
    let of = |h: &RandomState| h.hash_one((bytes, mime, part));
    let key = (of(&PRINTS[0]), of(&PRINTS[1]), bytes.len());
    let album = || ALBUM.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(had) = album().find(&key) {
        return had;
    }
    let read = match decode(bytes) {
        Some(picture) => Ready::picture(picture),
        None => Ready::file(bytes, mime, part),
    };
    album().add(key, read.clone());
    read
}

/// The most bytes of pixels kept for the next page.
const ALBUM_MOST: usize = 64 << 20;

static PRINTS: LazyLock<[RandomState; 2]> = LazyLock::new(Default::default);
static ALBUM: Mutex<Album> = Mutex::new(Album {
    all: Vec::new(),
    bytes: 0,
});

/// Two prints of a file, and its length.
type Print = (u64, u64, usize);

/// Pictures that were read, the last one asked for at the end.
struct Album {
    all: Vec<(Print, Ready)>,
    bytes: usize,
}

impl Album {
    fn find(&mut self, key: &Print) -> Option<Ready> {
        let at = self.all.iter().position(|(k, _)| k == key)?;
        let found = self.all.remove(at);
        let ready = found.1.clone();
        self.all.push(found);
        Some(ready)
    }

    fn add(&mut self, key: Print, ready: Ready) {
        let size = ready.size_of();
        if size > ALBUM_MOST / 4 || self.all.iter().any(|(k, _)| *k == key) {
            return;
        }
        self.bytes += size;
        self.all.push((key, ready));
        let mut gone = 0;
        while self.bytes > ALBUM_MOST {
            self.bytes -= self.all[gone].1.size_of();
            gone += 1;
        }
        self.all.drain(..gone);
    }
}

/// Any picture file with pixels, for a script.
pub(crate) fn decode_any(bytes: &[u8]) -> Option<Picture> {
    prism_image::decode(bytes).or_else(|| decode(bytes))
}

/// Decodes a JPEG or WebP picture; the other kinds are PRISM's own work.
fn decode(bytes: &[u8]) -> Option<Picture> {
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        use zune_jpeg::zune_core::{
            bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions,
        };
        let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
        let mut file = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
        file.decode_headers().ok()?;
        let (w, h) = file.dimensions()?;
        let mut picture = Picture::new(w as u32, h as u32)?;
        file.decode_into(&mut picture.pixels).ok()?;
        return Some(picture);
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        let mut file = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes)).ok()?;
        let (w, h) = file.dimensions();
        let mut picture = Picture::new(w, h)?;
        if file.has_alpha() {
            file.read_image(&mut picture.pixels).ok()?;
            return Some(picture);
        }
        let mut rgb = vec![0; w as usize * h as usize * 3];
        file.read_image(&mut rgb).ok()?;
        let pixels = picture.pixels.as_chunks_mut::<4>().0;
        for (to, &[r, g, b]) in pixels.iter_mut().zip(rgb.as_chunks::<3>().0) {
            *to = [r, g, b, 255];
        }
        return Some(picture);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_come_off_the_front() {
        let css = "@charset 'x'; /* a */ @import url( \"a.css\" ) print; @IMPORT 'b.css';\
                   @import 'c.css' layer(base); p{} @import 'late.css';";
        let (list, rest) = imports(css);
        let list: Vec<_> = list.iter().map(|i| (&*i.url, &*i.when)).collect();
        assert_eq!(
            list,
            [
                ("a.css", "@media print"),
                ("b.css", ""),
                ("c.css", "@layer base")
            ]
        );
        assert_eq!(rest, "p{} @import 'late.css';");
        for broken in ["@import", "@import url(", "@import 'x", "/*", "@import é;"] {
            imports(broken);
        }
    }

    #[test]
    fn addresses_in_a_sheet_are_seen_from_the_sheet() {
        let base = Url::parse("https://a.org/css/x.css").expect("reads");
        let whole = |css| whole_urls(css, &base);
        assert_eq!(
            whole("p{background:url(../i.png) red}"),
            "p{background:url(\"https://a.org/i.png\") red}"
        );
        assert_eq!(whole("url('b.png')"), "url('https://a.org/css/b.png')");
        for same in [
            "url(\"data:image/png;base64,A)B\")",
            "url(\"#a\")",
            "url(\"\")",
            // Escaped quotes, and quotes in an address without any, as
            // small pictures written into a sheet have.
            r#"a{b:url("data:image/svg+xml,<svg x=\"1\" y='2'/>")}c{}"#,
            r#"a{b:url( data:image/svg+xml,%3Csvg x=\"1\"/%3E )}c{}"#,
            r"url(data:x\)y)z",
        ] {
            assert_eq!(whole(same), same);
        }
        assert_eq!(whole("url(file:///etc/x)"), "url(\"file:///etc/x\")");
    }
}
