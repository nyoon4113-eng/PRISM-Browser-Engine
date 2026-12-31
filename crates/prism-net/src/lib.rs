// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PRISM's network: fetches a page and the files it needs.
//!
//! The hard parts are other people's work: `hyper` speaks HTTP/1.1
//! and HTTP/2, `rustls` keeps the connection private and checks who is at the other
//! end with the computer's own list of trusted certificates, and
//! `encoding_rs` turns old encodings into Unicode. PRISM's own part is
//! small: which addresses a page may ask for ([`resolve`]), fetching many
//! files at once ([`Fetcher::get_all`]), and working out what encoding a
//! page is in ([`text`]).
//!
//! Nothing a server sends is trusted. A file may be at most
//! [`MAX_BYTES`] long and take [`TIMEOUT`], and a page from the web can
//! read neither the computer's files nor its private network.

mod ahead;
mod ask;
mod base;
mod disk;
mod early;
mod encoding;
mod keep;
mod rules;
mod socket;
mod visit;
mod wire;

pub use ask::{Ask, Cookies, Reply};
pub use base::Base;
pub use encoding::text;
pub use rules::{Route, Rules};
pub use socket::{Socket, Word};
pub use url::Url;
pub use visit::{Form, Visit};

use crate::ahead::Ahead;
pub use crate::ahead::Rank;
use crate::keep::{Got, Kept, Terms};
use crate::wire::Wire;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard};
use std::time::Duration;

/// The most bytes one file may have.
pub const MAX_BYTES: u64 = 32 << 20;
/// The longest one answer may take.
pub const TIMEOUT: Duration = Duration::from_secs(20);
/// How many times in a row a server may send PRISM elsewhere.
const REDIRECTS: usize = 10;
/// How many files are fetched at once.
const LANES: usize = 12;
/// For how long a page's own files are not asked for again, even if their
/// server does not say they may be kept: a page may be made twice (without
/// its scripts the second time).
const SAME_PAGE: Duration = Duration::from_secs(10);

/// How PRISM names itself to servers.
const AGENT: &str =
    "Mozilla/5.0 (compatible; PRISM/0.0; +https://github.com/nyoon4113-eng/PRISM-Browser-Engine)";

/// A file that arrived.
#[derive(Debug, Clone)]
pub struct Resource {
    /// Where it came from in the end, after redirects.
    pub url: Url,
    /// The HTTP status, like 200 or 404. 200 for a file on disk.
    pub status: u16,
    /// Its media type in small letters, like `text/html`; empty if the
    /// server did not say.
    pub mime: String,
    /// The encoding the server named, if it did.
    pub charset: Option<String>,
    pub bytes: Vec<u8>,
    /// Set when the server wants the file saved and not shown: its name,
    /// or nothing.
    pub save_as: Option<String>,
    /// Whether the server set a cookie with it.
    pub cookies: bool,
    /// Whether it wants others not to hear who asks for its parts
    /// (`Referrer-Policy`).
    pub quiet: bool,
}

/// Whether a referrer policy lets nobody else hear where a request is from.
pub fn is_quiet(policy: &str) -> bool {
    let last = policy.rsplit(',').next().unwrap_or("").trim();
    let words = ["no-referrer", "same-origin", "never"];
    words.iter().any(|w| last.eq_ignore_ascii_case(w))
}

impl Resource {
    /// Whether the server found what was asked for.
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// Fetches files. Copies share their open connections and the files kept.
#[derive(Clone)]
pub struct Fetcher {
    shelf: Arc<Mutex<std::collections::HashMap<String, String>>>,
    /// What sites keep in databases, each apart from the others.
    bases: Arc<Mutex<std::collections::HashMap<String, Arc<Mutex<Base>>>>>,
    way: Arc<RwLock<Way>>,
    keep: Arc<keep::Keep>,
    barred: Arc<AtomicU64>,
    jar: Arc<visit::Jar>,
    /// The style sheets on their way.
    sheets: ahead::Sheets,
    /// The page whose files these are, if servers may hear its site's name.
    /// Some give their fonts and pictures only to sites they know.
    page: Option<Arc<Url>>,
    /// The pages a person may be about to go to.
    early: Arc<early::Early>,
    /// Whether nobody asked for what this copy fetches yet.
    ahead_of_time: bool,
}

/// The rules, and the connections made by them.
struct Way {
    rules: Rules,
    wire: Wire,
}

/// What a masked PRISM calls itself: nothing that sets it apart.
const NOBODY: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64)";

fn wire(rules: &Rules) -> Result<Wire, String> {
    Wire::new(rules, if rules.masked { NOBODY } else { AGENT })
}

impl Default for Fetcher {
    fn default() -> Fetcher {
        Fetcher::new()
    }
}

impl Fetcher {
    pub fn new() -> Fetcher {
        let rules = Rules::default();
        let wire = wire(&rules).expect("without a proxy there is nothing to get wrong");
        Fetcher {
            way: Arc::new(RwLock::new(Way { rules, wire })),
            keep: Arc::default(),
            barred: Arc::default(),
            jar: Arc::default(),
            shelf: Arc::default(),
            bases: Arc::default(),
            sheets: Default::default(),
            page: None,
            early: Arc::default(),
            ahead_of_time: false,
        }
    }

    /// A copy that fetches the files of `page`.
    pub fn for_page(&self, page: &Resource) -> Fetcher {
        let named = !page.quiet && matches!(page.url.scheme(), "http" | "https");
        Fetcher {
            page: named.then(|| Arc::new(page.url.clone())),
            ..self.clone()
        }
    }

    /// A copy that does not say which page its files are for.
    pub fn unnamed(&self) -> Fetcher {
        Fetcher {
            page: None,
            ..self.clone()
        }
    }

    /// What `to` is told about the page that asks: the name of its site,
    /// never the page's address.
    fn referer(&self, to: &Url, masked: bool) -> Option<String> {
        let page = self.page.as_ref()?;
        let own = page.origin() == to.origin();
        let open = page.scheme() == "https" && to.scheme() == "http";
        (own || (!masked && !open)).then(|| page.origin().ascii_serialization() + "/")
    }

    /// Fetches by these rules from now on, in every copy. When they change,
    /// the connections and files from before are let go of, so nothing
    /// learned one way is used the other.
    pub fn follow(&self, rules: Rules) -> Result<(), String> {
        if self.way().rules == rules {
            return Ok(());
        }
        let wire = wire(&rules)?;
        *self.way.write().unwrap_or_else(|e| e.into_inner()) = Way { rules, wire };
        self.keep.empty();
        self.early.clear();
        self.forget_everybody();
        Ok(())
    }

    /// Keeps files in `folder` too, so pages open sooner the next time PRISM
    /// runs. Only those that any visitor gets, and none while the rules hide
    /// who is there: what a server sent before could tell it who is back.
    pub fn use_folder(&self, folder: std::path::PathBuf) {
        self.keep.use_folder(folder);
    }

    fn to_disk(&self) -> bool {
        let way = self.way();
        !way.rules.masked && matches!(way.rules.route, Route::Direct)
    }

    fn way(&self) -> RwLockReadGuard<'_, Way> {
        self.way.read().unwrap_or_else(|e| e.into_inner())
    }

    /// How many files of pages the rules kept from being asked for.
    pub fn barred(&self) -> u64 {
        self.barred.load(Ordering::Relaxed)
    }

    /// Fetches one file, or says why it could not. One its server lets
    /// PRISM keep is not fetched again while it is good.
    pub fn get(&self, url: &Url) -> Result<Resource, String> {
        self.get_kept(url, Duration::ZERO)
    }

    /// Lets go of the kept file at `url`, so it is fetched anew next time,
    /// as when a person reloads a page.
    pub fn forget(&self, url: &Url) {
        let mut key = url.clone();
        key.set_fragment(None);
        self.keep.forget(&key);
    }

    fn get_kept(&self, url: &Url, least: Duration) -> Result<Resource, String> {
        if url.scheme() == "file" {
            return read_file(url);
        }
        let mut key = url.clone();
        key.set_fragment(None);
        self.keep.get(&key, least, self.to_disk(), |had| {
            self.fetch(&key, None, Rank::Rest, had)
        })
    }

    /// Fetches one file from the web, and says how long it may be kept.
    /// A visit takes its cookies and form along. Of a file that is kept the
    /// server is asked whether it changed.
    fn fetch(
        &self,
        url: &Url,
        visit: Option<&Visit>,
        rank: Rank,
        had: Option<&Kept>,
    ) -> Result<Got, String> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!("PRISM cannot open {}: addresses yet", url.scheme()));
        }
        let (rules, wire) = {
            let way = self.way();
            (way.rules.clone(), way.wire.clone())
        };
        if let Route::Closed(why) = &rules.route {
            return Err(why.clone());
        }
        let mut form = visit.and_then(|v| v.form.as_ref());
        let from = visit.and_then(|v| v.from.as_ref());
        let ask = |to: &Url, form: Option<&Form>| {
            let first = if visit.is_some() {
                "u=0, i"
            } else {
                rank.header()
            };
            let mut headers: Vec<(&str, String)> = vec![("priority", first.into())];
            if visit.is_none()
                && let Some(name) = self.referer(to, rules.masked)
            {
                headers.push(("referer", name));
            }
            // Only the place it came from can say this of a file.
            let had = had.filter(|h| h.file.url == *to).map(|h| &h.terms);
            for (name, value) in [
                ("if-none-match", had.and_then(|h| h.tag.as_ref())),
                ("if-modified-since", had.and_then(|h| h.changed.as_ref())),
            ] {
                if let Some(value) = value {
                    headers.push((name, value.clone()));
                }
            }
            if self.ahead_of_time {
                headers.push(("sec-purpose", "prefetch".into()));
            }
            if rules.masked {
                headers.push(("sec-gpc", "1".into()));
                headers.push(("dnt", "1".into()));
            }
            // Another site's form goes without knowing who sends it.
            let own = from.is_some_and(|f| visit::same_site(f, to));
            if visit.is_some()
                && (form.is_none() || own)
                && let Some(cookies) = self.jar.header(to)
            {
                headers.push(("cookie", cookies));
            }
            let mut request = http::Request::get(to.as_str());
            let mut body = Vec::new();
            if let Some(form) = form {
                headers.push(("content-type", form.kind.clone()));
                let origin = from.map_or("null".into(), |f| f.origin().ascii_serialization());
                headers.push(("origin", origin));
                body.clone_from(&form.body);
                request = http::Request::post(to.as_str());
            }
            let request = headers
                .into_iter()
                .fold(request, |r, (k, v)| r.header(k, v));
            wire.run(request.body(body).map_err(|e| e.to_string())?)
        };
        let mut address = rules.clean(url);
        for step in 0..=REDIRECTS {
            address.set_fragment(None);
            let mut first = None;
            if rules.secure_first
                && form.is_none()
                && address.scheme() == "http"
                && !is_private(&address)
            {
                let mut secure = address.clone();
                if address.port().is_none() && secure.set_scheme("https").is_ok() {
                    first = ask(&secure, None).ok().filter(|a| a.status() < 400);
                    if first.is_some() {
                        address = secure;
                    }
                }
            }
            let answer = match first {
                Some(answer) => answer,
                None => ask(&address, form)?,
            };
            if visit.is_some() {
                for set in answer.headers.get_all("set-cookie") {
                    self.jar.keep(set.to_str().unwrap_or(""), &address);
                }
            }
            let header = |name: &str| answer.headers.get(name).and_then(|v| v.to_str().ok());
            let status = answer.status();
            // Each step is checked like a link, so a server cannot send
            // PRISM on to the computer's own network.
            if matches!(status, 301 | 302 | 303 | 307 | 308)
                && let Some(to) = header("location")
            {
                address = resolve(&address, to).ok_or("it leads to a place it may not")?;
                address = rules.clean(&address);
                // Only these two ask for the form again.
                if !matches!(status, 307 | 308) {
                    form = None;
                }
                continue;
            }
            let (mime, charset) = media_type(header("content-type").unwrap_or(""));
            let mut terms = Terms::of(header);
            // Where a server sends PRISM may change sooner than the file.
            if step > 0
                && let Some(terms) = &mut terms
            {
                terms.good_for = Duration::ZERO;
            }
            if status == 304 && had.is_some() {
                return Ok(Got::Same(terms.unwrap_or_default()));
            }
            let save_as = header("content-disposition").and_then(attached);
            let cookies = answer.headers.contains_key("set-cookie");
            let quiet = header("referrer-policy").is_some_and(is_quiet);
            let mut ahead = (visit.is_some() && status < 400 && mime == "text/html").then(|| {
                let page = (!quiet).then(|| Arc::new(address.clone()));
                let net = Fetcher {
                    page,
                    ahead_of_time: false,
                    ..self.clone()
                };
                Ahead::new(net, address.clone())
            });
            let mut seen = |page: &[u8]| {
                if let Some(ahead) = &mut ahead {
                    ahead.read(page);
                }
            };
            let bytes = answer.read(MAX_BYTES, &mut seen)?;
            let file = Resource {
                url: address,
                status,
                mime,
                charset,
                save_as,
                cookies,
                quiet,
                bytes,
            };
            return Ok(Got::New(file, terms));
        }
        Err("it leads from place to place without end".into())
    }

    /// Fetches a file that is part of a page: one that came moments ago is
    /// not asked for again. `None` if it did not arrive or was not found.
    pub fn get_for_page(&self, url: &Url) -> Option<Resource> {
        self.get_as(url, Rank::Rest)
    }

    /// The same for one that is needed sooner than others.
    pub fn get_as(&self, url: &Url, rank: Rank) -> Option<Resource> {
        if self.way().rules.bars(url) {
            self.barred.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        if url.scheme() == "file" {
            return self.get(url).ok().filter(Resource::ok);
        }
        if url.scheme() == "data" {
            return written_out(url);
        }
        let mut key = url.clone();
        key.set_fragment(None);
        let fetch = |had: Option<&Kept>| {
            let _coming = match rank {
                Rank::Sheet => Some(self.sheets.one()),
                _ => None,
            };
            if rank == Rank::Script {
                self.sheets.wait();
            }
            self.fetch(&key, None, rank, had)
        };
        self.keep
            .get(&key, SAME_PAGE, self.to_disk(), fetch)
            .ok()
            .filter(Resource::ok)
    }

    /// Fetches every file in `urls`, several at once, and gives them in the
    /// same order. One that did not arrive, or was not found, is `None`.
    pub fn get_all(&self, urls: &[Url], rank: Rank) -> Vec<Option<Resource>> {
        let next = AtomicUsize::new(0);
        let done = Mutex::new(vec![None; urls.len()]);
        std::thread::scope(|s| {
            for _ in 0..LANES.min(urls.len()) {
                s.spawn(|| {
                    while let Some((i, url)) = {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        urls.get(i).map(|u| (i, u))
                    } {
                        let got = self.get_as(url, rank);
                        done.lock().expect("no lane panics")[i] = got;
                    }
                });
            }
        });
        done.into_inner().expect("no lane panics")
    }
}

/// The file that a `data:` address holds itself.
fn written_out(url: &Url) -> Option<Resource> {
    let data = prism_image::data::parse(url.as_str())?;
    Some(Resource {
        url: url.clone(),
        status: 200,
        mime: data.mime,
        charset: None,
        bytes: data.bytes,
        save_as: None,
        cookies: false,
        quiet: false,
    })
}

/// Fills `bytes` with numbers nobody can guess.
pub fn random(bytes: &mut [u8]) {
    aws_lc_rs::rand::fill(bytes).expect("the system gives random numbers");
}

/// Packs or unpacks bytes in one of the ways `CompressionStream` knows:
/// `gzip`, `deflate` or `deflate-raw`. None if they are damaged, or would
/// come to more than 256 MB.
pub fn squeeze(how: &str, pack: bool, bytes: &[u8]) -> Option<Vec<u8>> {
    use flate2::{Compression, bufread};
    use std::io::Read;
    const MOST: u64 = 256 << 20;
    let level = Compression::default();
    let from: Box<dyn Read> = match (how, pack) {
        ("gzip", true) => Box::new(bufread::GzEncoder::new(bytes, level)),
        ("gzip", false) => Box::new(bufread::GzDecoder::new(bytes)),
        ("deflate", true) => Box::new(bufread::ZlibEncoder::new(bytes, level)),
        ("deflate", false) => Box::new(bufread::ZlibDecoder::new(bytes)),
        ("deflate-raw", true) => Box::new(bufread::DeflateEncoder::new(bytes, level)),
        ("deflate-raw", false) => Box::new(bufread::DeflateDecoder::new(bytes)),
        _ => return None,
    };
    let mut out = Vec::new();
    from.take(MOST + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= MOST).then_some(out)
}

/// The digest of `bytes` that the web knows as `name`, like `SHA-256`.
pub fn digest(name: &str, bytes: &[u8]) -> Option<Vec<u8>> {
    use aws_lc_rs::digest;
    let how = match name {
        "SHA-1" => &digest::SHA1_FOR_LEGACY_USE_ONLY,
        "SHA-256" => &digest::SHA256,
        "SHA-384" => &digest::SHA384,
        "SHA-512" => &digest::SHA512,
        _ => return None,
    };
    Some(digest::digest(how, bytes).as_ref().to_vec())
}

fn read_file(url: &Url) -> Result<Resource, String> {
    let path = url
        .to_file_path()
        .map_err(|()| "not a file on this computer".to_owned())?;
    let size = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
    if size > MAX_BYTES {
        return Err("the file is too big".into());
    }
    let end = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let mime = match end.to_ascii_lowercase().as_str() {
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "txt" | "md" => "text/plain",
        "png" => "image/png",
        "gif" => "image/gif",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        _ => "text/html",
    };
    Ok(Resource {
        url: url.clone(),
        status: 200,
        mime: mime.into(),
        charset: None,
        save_as: None,
        cookies: false,
        quiet: false,
        bytes: std::fs::read(path).map_err(|e| e.to_string())?,
    })
}

/// The name of a file the server wants saved and not shown, from its
/// `Content-Disposition`; empty if it gives none.
fn attached(text: &str) -> Option<String> {
    let mut parts = text.split(';').map(str::trim);
    if !parts.next()?.eq_ignore_ascii_case("attachment") {
        return None;
    }
    let name = parts.find_map(|p| {
        let (key, value) = p.split_once('=')?;
        let named = key.trim().eq_ignore_ascii_case("filename");
        named.then(|| value.trim().trim_matches('"').to_owned())
    });
    Some(name.unwrap_or_default())
}

/// A `Content-Type` split into its media type and its `charset`.
fn media_type(text: &str) -> (String, Option<String>) {
    let mut parts = text.split(';');
    let mime = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let charset = parts.find_map(|p| {
        let (name, value) = p.split_once('=')?;
        let value = value.trim().trim_matches('"');
        name.trim()
            .eq_ignore_ascii_case("charset")
            .then(|| value.to_owned())
    });
    (mime, charset)
}

/// The address `link` means on the page at `base`, if that page may ask for
/// it. A page from the web may only ask the web, and not the computer it
/// is shown on or its private network, unless it came from there itself.
pub fn resolve(base: &Url, link: &str) -> Option<Url> {
    let url = base.join(link.trim()).ok()?;
    let allowed = match url.scheme() {
        "http" | "https" => base.scheme() == "file" || is_private(base) || !is_private(&url),
        "file" => base.scheme() == "file",
        _ => false,
    };
    allowed.then_some(url)
}

/// Whether the address names this computer or its private network. Only
/// what is written is looked at, not what a name leads to.
fn is_private(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            name == "localhost" || name.ends_with(".localhost") || name.ends_with(".local")
        }
        Some(url::Host::Ipv4(ip)) => private_ip(ip.into()),
        Some(url::Host::Ipv6(ip)) => private_ip(ip.to_canonical()),
        None => false,
    }
}

fn private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified()
        }
        IpAddr::V6(ip) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
        }
    }
}

/// What a person typed as an address: a full one, a file, or a name like
/// `example.com`, which gets `https://`.
pub fn typed(text: &str) -> Option<Url> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let path = std::path::Path::new(text);
    if let Ok(full) = path.canonicalize() {
        return Url::from_file_path(full).ok();
    }
    match Url::parse(text) {
        Ok(url) if matches!(url.scheme(), "http" | "https" | "file") => Some(url),
        // `localhost:8000` reads as a scheme and a path.
        _ => {
            let near = text.starts_with("localhost") || text.starts_with("127.0.0.1");
            let scheme = if near { "http" } else { "https" };
            Url::parse(&format!("{scheme}://{text}")).ok()
        }
    }
}
