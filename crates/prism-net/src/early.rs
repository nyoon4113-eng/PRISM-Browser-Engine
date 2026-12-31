// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pages fetched a moment before somebody goes to them: while the mouse is
//! on their link, or its button is on its way down.
//!
//! Only what cannot do harm is fetched like this: plain pages of sites that
//! do not know the person, never one of this computer or its network. The
//! server is told that nobody may look (`Sec-Purpose`), and what it sets
//! counts only once somebody does.

use crate::keep::Got;
use crate::visit::Jar;
use crate::{Fetcher, Rank, Resource, Url, Visit, is_private};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long a page is good for if nobody goes there.
const GOOD_FOR: Duration = Duration::from_secs(20);
/// The most pages at a time.
const MOST: usize = 3;
/// Words in addresses that do something when they are opened.
const DOES: [&str; 8] = [
    "logout",
    "signout",
    "log-out",
    "sign-out",
    "delete",
    "remove",
    "unsubscribe",
    "download",
];

/// A page that came early, and the cookies that came with it.
pub(crate) struct Page {
    pub file: Resource,
    pub cookies: Vec<(String, Url)>,
}

#[derive(Default)]
enum Flight {
    #[default]
    Coming,
    Here(Box<Page>),
    /// It did not come, or was taken.
    Gone,
}

type Slot = Arc<(Mutex<Flight>, Condvar)>;

struct Ask {
    url: Url,
    at: Instant,
    slot: Slot,
}

#[derive(Default)]
pub(crate) struct Early(Mutex<Vec<Ask>>);

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|e| e.into_inner())
}

fn bare(url: &Url) -> Url {
    let mut url = url.clone();
    url.set_fragment(None);
    url
}

impl Early {
    /// The page at `url`, if it was asked for and is good; waits for it if
    /// it is on its way.
    pub fn take(&self, url: &Url) -> Option<Page> {
        let url = bare(url);
        let slot = {
            let mut all = lock(&self.0);
            all.retain(|a| a.at.elapsed() < GOOD_FOR);
            let i = all.iter().position(|a| a.url == url)?;
            all.remove(i).slot
        };
        let flight = lock(&slot.0);
        let landed = slot.1.wait_while(flight, |f| matches!(f, Flight::Coming));
        let mut flight = landed.unwrap_or_else(|e| e.into_inner());
        match std::mem::replace(&mut *flight, Flight::Gone) {
            Flight::Here(page) => Some(*page),
            _ => None,
        }
    }

    pub fn clear(&self) {
        lock(&self.0).clear();
    }

    /// Room for one more page, if it is not on its way already.
    fn add(&self, url: Url) -> Option<Slot> {
        let mut all = lock(&self.0);
        all.retain(|a| a.at.elapsed() < GOOD_FOR);
        if all.iter().any(|a| a.url == url) {
            return None;
        }
        if all.len() == MOST {
            all.remove(0);
        }
        let slot = Slot::default();
        all.push(Ask {
            url,
            at: Instant::now(),
            slot: slot.clone(),
        });
        Some(slot)
    }
}

/// Lands the flight whatever happens, so nobody waits for good.
struct Landing(Slot);

impl Drop for Landing {
    fn drop(&mut self) {
        let mut flight = lock(&self.0.0);
        if matches!(*flight, Flight::Coming) {
            *flight = Flight::Gone;
        }
        self.0.1.notify_all();
    }
}

impl Fetcher {
    /// Fetches the page at `url` and the files it names, because somebody
    /// seems about to go there. Nothing shows of this unless they do.
    pub fn prepare(&self, url: &Url) {
        let words = url.as_str().to_ascii_lowercase();
        let plain = matches!(url.scheme(), "http" | "https")
            && url.query().is_none()
            && !is_private(url)
            && !DOES.iter().any(|w| words.contains(w));
        let rules = self.way().rules.clone();
        if !plain || rules.masked || rules.bars(url) || self.jar.header(url).is_some() {
            return;
        }
        let url = bare(url);
        if self
            .keep
            .find(&url, crate::SAME_PAGE, self.to_disk())
            .is_ok()
        {
            return;
        }
        let Some(slot) = self.early.add(url.clone()) else {
            return;
        };
        self.fetch_early(url, slot);
    }

    fn fetch_early(&self, url: Url, slot: Slot) {
        let net = Fetcher {
            jar: Arc::new(Jar::noting()),
            page: None,
            ahead_of_time: true,
            ..self.clone()
        };
        let run = move || {
            let landing = Landing(slot);
            let visit = Visit::from(url);
            if let Ok(Got::New(file, _)) = net.fetch(&visit.url, Some(&visit), Rank::Sheet, None)
                && file.ok()
                && file.save_as.is_none()
                && file.mime == "text/html"
            {
                let cookies = net.jar.noted();
                *lock(&landing.0.0) = Flight::Here(Box::new(Page { file, cookies }));
            }
        };
        // Without a thread for it, it comes when it is asked for.
        let _ = std::thread::Builder::new().name("early".into()).spawn(run);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// A server that gives each request's number, whether it was early and
    /// its cookies.
    fn serve() -> Url {
        let server = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let at = server.local_addr().expect("an address");
        std::thread::spawn(move || {
            for (n, stream) in server.incoming().flatten().enumerate() {
                let mut read = BufReader::new(stream.try_clone().expect("a stream"));
                let mut head = String::new();
                while read.read_line(&mut head).is_ok_and(|n| n > 2) {}
                let head = head.to_lowercase();
                let early = head.contains("sec-purpose: prefetch");
                let status = match early && head.starts_with("get /busy") {
                    true => "503 Not Now",
                    false => "200 OK",
                };
                let known = head.contains("cookie: a=1");
                let body = format!("{n} {early} {known}");
                let _ = write!(
                    &stream,
                    "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nSet-Cookie: a=1\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Url::parse(&format!("http://{at}/")).expect("reads")
    }

    fn early(net: &Fetcher, url: &Url) {
        let slot = net.early.add(url.clone()).expect("room");
        net.fetch_early(url.clone(), slot);
    }

    fn go(net: &Fetcher, url: &Url) -> String {
        let page = net.visit(&url.clone().into()).expect("comes");
        String::from_utf8(page.bytes).expect("text")
    }

    #[test]
    fn a_page_that_came_early_is_there_once() {
        let (net, url) = (Fetcher::new(), serve());
        early(&net, &url);
        // It is not asked for twice, and until somebody looks, the site has
        // left nothing here.
        assert!(net.early.add(url.clone()).is_none());
        assert_eq!(net.jar.header(&url), None);
        assert_eq!(go(&net, &url), "0 true false");
        assert!(net.jar.header(&url).is_some());
        // The next time the site knows who comes.
        assert_eq!(go(&net, &url), "1 false true");
    }

    #[test]
    fn a_server_may_say_no() {
        let (net, url) = (Fetcher::new(), serve());
        let busy = url.join("busy").expect("reads");
        early(&net, &busy);
        assert_eq!(go(&net, &busy), "1 false false");
    }

    #[test]
    fn some_pages_are_never_asked_for_early() {
        let net = Fetcher::new();
        for url in [
            "http://192.168.0.1/",
            "http://localhost/",
            "https://example.com/?q=1",
            "https://example.com/account/logout",
            "file:///etc/hosts",
        ] {
            net.prepare(&Url::parse(url).expect("reads"));
        }
        assert!(lock(&net.early.0).is_empty());
    }
}
