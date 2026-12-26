// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a page's scripts fetch, and what stays open for them: requests,
//! sockets and workers have threads of their own, and what comes from them
//! waits here for the page's next turn.

#[cfg(feature = "js")]
use crate::worker;
use prism_layout::Shaper;
use prism_net::{Ask, Cookies, Fetcher, Rank, Reply, Socket, Url, Word, resolve, text};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Requests of one page under way at once.
const LANES: usize = 16;

/// An answer: the request's number, its description in JSON (empty if it
/// failed) and its bytes.
pub(crate) type Arrival = (u32, String, Vec<u8>);

/// One request, read from what `lib/page/net.js` writes.
struct Wanted {
    id: u32,
    kind: Kind,
}

enum Kind {
    /// A part of the page: it comes as text. With whether it is a module, if
    /// it is a script.
    File(Url, Option<bool>),
    Data(Ask),
    /// It may not be asked for.
    Refused,
}

#[derive(Default)]
struct Line {
    wanted: VecDeque<Wanted>,
    lanes: usize,
    over: bool,
}

/// What comes for a page's scripts.
pub(crate) enum News {
    Answer(Arrival),
    /// Something from a socket or worker (`what`) with this number.
    Heard {
        what: &'static str,
        id: u32,
        text: String,
        body: Vec<u8>,
    },
    /// What a worker drew for the canvas `node`.
    Frame(u32, prism_image::Picture),
    /// A line for the console.
    Print(String),
    /// The worker that reads this is to end.
    Over,
}

/// Called from any thread when there is something for a page's next turn.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Where news for one page or worker go.
#[derive(Clone)]
pub(crate) struct Post {
    tx: Sender<News>,
    waker: Option<Waker>,
    /// Something was sent since it was last read.
    fresh: Arc<AtomicBool>,
    /// Whether [`News::Over`] was sent, for a worker that is too busy to
    /// read it.
    over: Arc<AtomicBool>,
}

impl Post {
    /// False if nobody is there to read it.
    pub fn send(&self, news: News) -> bool {
        if matches!(news, News::Over) {
            self.over.store(true, Ordering::Relaxed);
        }
        let there = self.tx.send(news).is_ok();
        let first = !self.fresh.swap(true, Ordering::AcqRel);
        if let Some(wake) = self.waker.as_ref().filter(|_| there && first) {
            wake();
        }
        there
    }
}

/// Who asks: whose cookies and databases, and where its links start from.
pub(crate) struct From<'a> {
    pub url: &'a Url,
    pub base: &'a Url,
}

/// What [`Web::work`] knows.
pub(crate) const WORK: [&str; 6] = ["db", "socket", "say", "worker", "post", "dismiss"];

/// Workers of one page at once.
const CREW: usize = 16;

/// The network as one page has it.
pub(crate) struct Web {
    pub net: Fetcher,
    line: Arc<Mutex<Line>>,
    post: Post,
    rx: Receiver<News>,
    /// How many answers are still to come.
    pub waiting: usize,
    /// More came than was read in the last turn.
    pub more: bool,
    sockets: HashMap<u32, Socket>,
    crew: HashMap<u32, Post>,
    /// For the text its workers draw.
    shaper: Arc<dyn Shaper>,
    /// The transactions that are not over, with the site they are of.
    open: HashSet<(String, u32)>,
}

impl Web {
    pub fn new(net: Fetcher, waker: Option<Waker>, shaper: Arc<dyn Shaper>) -> Web {
        let (tx, rx) = channel();
        Web {
            net,
            line: Arc::default(),
            post: Post {
                tx,
                waker,
                fresh: Arc::default(),
                over: Arc::default(),
            },
            rx,
            waiting: 0,
            more: false,
            sockets: HashMap::new(),
            crew: HashMap::new(),
            shaper,
            open: HashSet::new(),
        }
    }

    /// Whether this was told to end.
    #[cfg(feature = "js")]
    pub fn is_over(&self) -> bool {
        self.post.over.load(Ordering::Relaxed)
    }

    pub fn post(&self) -> Post {
        self.post.clone()
    }

    /// Whether something came that was not read.
    pub fn is_fresh(&self) -> bool {
        self.more || self.post.fresh.load(Ordering::Acquire)
    }

    /// Reading starts: what comes from here on is news again.
    pub fn read(&self) {
        self.post.fresh.store(false, Ordering::Release);
    }

    /// Whether something may come still.
    pub fn is_live(&self) -> bool {
        self.waiting > 0 || !self.sockets.is_empty() || !self.crew.is_empty()
    }

    /// Whether the page has to look for news by itself, as nobody tells it
    /// when some come.
    pub fn is_watched(&self) -> bool {
        self.post.waker.is_none() && self.is_live()
    }

    /// Sends a request on its way.
    pub fn send(&mut self, from: &Url, about: &str, body: Vec<u8>) {
        self.waiting += 1;
        let wanted = read(from, about, body);
        let mut line = self.line.lock().expect("no lane panics");
        line.wanted.push_back(wanted);
        if line.lanes >= LANES {
            return;
        }
        line.lanes += 1;
        let (net, post, shared) = (self.net.clone(), self.post(), self.line.clone());
        let lane = move || {
            loop {
                let next = {
                    let mut line = shared.lock().expect("no lane panics");
                    let next = line.wanted.pop_front().filter(|_| !line.over);
                    if next.is_none() {
                        line.lanes -= 1;
                    }
                    next
                };
                let Some(wanted) = next else { return };
                #[cfg(feature = "js")]
                let module = match wanted.kind {
                    Kind::File(_, script) => script,
                    _ => None,
                };
                let answer = fetch(&net, wanted);
                // A script is read here, while the page goes on.
                #[cfg(feature = "js")]
                let ahead = module.and_then(|module| {
                    prism_js::ready::Ahead::new(std::str::from_utf8(&answer.2).ok()?, module)
                });
                if !post.send(News::Answer(answer)) {
                    return;
                }
                #[cfg(feature = "js")]
                if let Some(ahead) = ahead {
                    ahead.read();
                }
            }
        };
        if std::thread::Builder::new()
            .name("scripts".into())
            // The script engine needs room to read deep programs.
            .stack_size(16 << 20)
            .spawn(lane)
            .is_err()
        {
            line.lanes -= 1;
        }
    }

    /// Sends one and waits for its answer.
    pub fn send_now(&self, from: &Url, about: &str, body: Vec<u8>) -> (String, Vec<u8>) {
        let (_, about, body) = fetch(&self.net, read(from, about, body));
        (about, body)
    }

    /// The next of what has come, waiting for it as long as `wait`.
    pub fn news(&mut self, wait: Option<Duration>) -> Option<News> {
        let got = match wait {
            None => self.rx.try_recv().ok()?,
            Some(wait) => self.rx.recv_timeout(wait).ok()?,
        };
        match &got {
            News::Answer(_) => self.waiting = self.waiting.saturating_sub(1),
            News::Heard { what, id, text, .. } => match *what {
                "socket" if text.starts_with("closed") => {
                    self.sockets.remove(id);
                }
                "worker" if text == "over" => {
                    self.crew.remove(id);
                }
                _ => {}
            },
            _ => {}
        }
        Some(got)
    }

    /// Does what `lib/page/connect.js` and `data.js` ask by name.
    pub fn work(
        &mut self,
        from: &From,
        what: &str,
        text: &str,
        body: Vec<u8>,
    ) -> Option<(String, Vec<u8>)> {
        let done = || Some(Default::default());
        let mut lines = text.split('\n');
        let mut words = text.split(' ');
        let mut id = || words.next()?.parse::<u32>().ok();
        match what {
            "db" => self.base(from.url, text, &body),
            "socket" => {
                let id = lines.next()?.parse().ok()?;
                let url = Url::parse(lines.next()?).ok()?;
                let protocols: Vec<String> = lines.map(str::to_owned).collect();
                let post = self.post();
                let hear = move |word| {
                    let (text, body) = match word {
                        Word::Open(protocol) => ("open".into(), protocol.into_bytes()),
                        Word::Text(s) => ("text".into(), s.into_bytes()),
                        Word::Bytes(b) => ("bytes".into(), b),
                        Word::Closed(code, why, clean) => (
                            format!("closed {code} {}", u8::from(clean)),
                            why.into_bytes(),
                        ),
                    };
                    let what = "socket";
                    post.send(News::Heard {
                        what,
                        id,
                        text,
                        body,
                    });
                };
                let socket = self.net.socket(from.url, &url, &protocols, hear);
                self.sockets.insert(id, socket);
                done()
            }
            "say" => {
                let socket = self.sockets.get(&id()?)?;
                let words_ = String::from_utf8_lossy(&body);
                match words.next()? {
                    "text" => socket.text(words_.into()),
                    "bytes" => socket.bytes(body),
                    _ => socket.close(words.next()?.parse().ok()?, &words_),
                }
                done()
            }
            #[cfg(feature = "js")]
            "worker" => {
                let id = lines.next()?.parse().ok()?;
                let (url, kind) = (lines.next()?.to_owned(), lines.next()?);
                if self.crew.len() >= CREW {
                    return None;
                }
                let post = worker::start(worker::Job {
                    id,
                    module: kind == "module",
                    name: lines.next().unwrap_or("").into(),
                    source: String::from_utf8_lossy(&body).into(),
                    site: from.url.clone(),
                    base: Url::parse(&url).ok().filter(|u| u.has_host()),
                    from: from.base.clone(),
                    url,
                    net: self.net.clone(),
                    shaper: self.shaper.clone(),
                    post: self.post(),
                })?;
                self.crew.insert(id, post);
                done()
            }
            "post" => {
                let (id, port) = text.split_once(' ')?;
                self.crew.get(&id.parse().ok()?)?.send(News::Heard {
                    what: "parent",
                    id: 0,
                    text: port.into(),
                    body,
                });
                done()
            }
            "dismiss" => {
                self.crew.remove(&id()?)?.send(News::Over);
                done()
            }
            _ => None,
        }
    }

    /// The databases of the page's site.
    fn base(&mut self, url: &Url, text: &str, body: &[u8]) -> Option<(String, Vec<u8>)> {
        let site = match url.scheme() {
            "file" => "file:".to_owned(),
            _ if url.origin().is_tuple() => url.origin().ascii_serialization(),
            _ => return None,
        };
        let mut lines = text.split('\n');
        let (what, table, args) = (lines.next()?, lines.next()?, lines.next()?);
        let mut args = args.split(' ').map(|n| n.parse::<u32>().unwrap_or(0));
        let first = args.next().unwrap_or(0);
        let parts = unframed(body)?;
        let base = self.net.base(&site);
        let mut base = base.lock().unwrap_or_else(|e| e.into_inner());
        let done = || Some(Default::default());
        match (what, &parts[..]) {
            ("there", _) => done(),
            ("begin", _) => {
                let scope = table.split(' ').map(str::to_owned).collect();
                let id = base.begin(scope, first == 1)?;
                self.open.insert((site, id));
                Some((id.to_string(), Vec::new()))
            }
            ("end", _) => {
                let keep = args.next() == Some(1);
                if self.open.remove(&(site, first)) {
                    base.end(first, keep);
                }
                done()
            }
            ("put", &[key, value]) => base.put(first, table, key, value).then(Default::default),
            ("get", &[key]) => match base.get(table, key) {
                Some(value) => Some(("1".into(), value.into())),
                None => done(),
            },
            ("rows", &[from, to]) => {
                let most = args
                    .next()
                    .filter(|&n| n != 0)
                    .map_or(usize::MAX, |n| n as usize);
                let mut out = Vec::new();
                for (key, value) in base.rows(table, [from, to], first == 1, most) {
                    for part in [key, value] {
                        out.extend((part.len() as u32).to_le_bytes());
                        out.extend(part);
                    }
                }
                Some((String::new(), out))
            }
            ("count", &[from, to]) => Some((base.count(table, [from, to]).to_string(), Vec::new())),
            ("remove", &[from, to]) => {
                base.remove(first, table, [from, to]);
                done()
            }
            ("drop", _) => {
                base.drop_tables(first, table);
                done()
            }
            _ => None,
        }
    }
}

/// The parts of what `framed` in `lib/page/data.js` put in one piece: each
/// after its length.
fn unframed(mut bytes: &[u8]) -> Option<Vec<&[u8]>> {
    let mut parts = Vec::new();
    while !bytes.is_empty() {
        let (size, rest) = bytes.split_first_chunk::<4>()?;
        let (part, rest) = rest.split_at_checked(u32::from_le_bytes(*size) as usize)?;
        parts.push(part);
        bytes = rest;
    }
    Some(parts)
}

impl Drop for Web {
    fn drop(&mut self) {
        if let Ok(mut line) = self.line.lock() {
            line.over = true;
        }
        for post in self.crew.values() {
            post.send(News::Over);
        }
        for (site, id) in self.open.drain() {
            let base = self.net.base(&site);
            base.lock()
                .unwrap_or_else(|e| e.into_inner())
                .end(id, false);
        }
    }
}

fn read(from: &Url, about: &str, body: Vec<u8>) -> Wanted {
    let mut lines = about.split('\n');
    let mut next = || lines.next().unwrap_or("");
    let id = next().parse().unwrap_or(0);
    let (url, method, how, cookies) = (next(), next(), next(), next());
    let Some(url) = resolve(from, url) else {
        return Wanted {
            id,
            kind: Kind::Refused,
        };
    };
    let kind = match how {
        "script" | "style" | "module" => Kind::File(
            url,
            match how {
                "script" => Some(false),
                "module" => Some(true),
                _ => None,
            },
        ),
        _ => Kind::Data(Ask {
            url,
            method: method.into(),
            headers: (lines.filter_map(|l| l.split_once(':')))
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
            body,
            from: from.clone(),
            cookies: match cookies {
                "omit" => Cookies::Never,
                "include" => Cookies::Site,
                _ => Cookies::Own,
            },
            blind: how == "no-cors",
        }),
    };
    Wanted { id, kind }
}

fn fetch(net: &Fetcher, wanted: Wanted) -> Arrival {
    let id = wanted.id;
    match wanted.kind {
        Kind::Refused => (id, String::new(), Vec::new()),
        Kind::File(url, _) => match net.get_as(&url, Rank::Script) {
            Some(file) => {
                let body = text(&file.bytes, file.charset.as_deref()).into_bytes();
                let reply = Reply {
                    status: 200,
                    url: file.url.into(),
                    ..Reply::default()
                };
                (id, describe(&reply), body)
            }
            None => (id, String::new(), Vec::new()),
        },
        Kind::Data(ask) => match net.ask(&ask) {
            Ok(reply) => (id, describe(&reply), reply.body),
            Err(_) => (id, String::new(), Vec::new()),
        },
    }
}

/// `s` as JSON writes it.
pub(crate) fn quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn describe(reply: &Reply) -> String {
    let headers = reply.headers.iter();
    let headers: Vec<String> = headers
        .map(|(k, v)| format!("[{},{}]", quoted(k), quoted(v)))
        .collect();
    format!(
        "{{\"status\":{},\"url\":{},\"opaque\":{},\"headers\":[{}]}}",
        reply.status,
        quoted(&reply.url),
        reply.opaque,
        headers.join(",")
    )
}
