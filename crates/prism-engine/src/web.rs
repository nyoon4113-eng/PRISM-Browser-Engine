// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a page's scripts fetch: requests go out on threads of their own,
//! and their answers wait here for the page's next turn.

use prism_net::{Ask, Cookies, Fetcher, Reply, Url, resolve, text};
use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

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
    /// A part of the page, like a script: it comes as text.
    File(Url),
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

/// The network as one page has it.
pub(crate) struct Web {
    pub net: Fetcher,
    line: Arc<Mutex<Line>>,
    tx: Sender<Arrival>,
    rx: Receiver<Arrival>,
    /// How many answers are still to come.
    pub waiting: usize,
}

impl Web {
    pub fn new(net: Fetcher) -> Web {
        let (tx, rx) = channel();
        Web {
            net,
            line: Arc::default(),
            tx,
            rx,
            waiting: 0,
        }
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
        let (net, tx, shared) = (self.net.clone(), self.tx.clone(), self.line.clone());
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
                if tx.send(fetch(&net, wanted)).is_err() {
                    return;
                }
            }
        };
        if std::thread::Builder::new()
            .name("scripts".into())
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

    /// The next answer that has come.
    pub fn arrived(&mut self) -> Option<Arrival> {
        let got = self.rx.try_recv().ok()?;
        self.waiting = self.waiting.saturating_sub(1);
        Some(got)
    }
}

impl Drop for Web {
    fn drop(&mut self) {
        if let Ok(mut line) = self.line.lock() {
            line.over = true;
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
        "script" | "style" => Kind::File(url),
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
        Kind::File(url) => match net.get_for_page(&url) {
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
