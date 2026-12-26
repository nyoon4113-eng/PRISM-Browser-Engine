// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a page's scripts ask the web for, as `fetch` does.
//!
//! A script may read what its own site sends it. What another site sends
//! it may only read if that site says so, and what could change something
//! there is announced first: the rules browsers call CORS. Cookies go only
//! to the owner of the page, as in [`crate::visit`], whatever the script
//! asks for.

use crate::{Fetcher, MAX_BYTES, REDIRECTS, Route, Url, is_private, resolve, visit};
use std::sync::atomic::Ordering;
use ureq::http;

/// Whether cookies go along.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cookies {
    Never,
    /// To the page's own origin.
    #[default]
    Own,
    /// To every address of the page's owner.
    Site,
}

/// One request of a script.
#[derive(Clone, Debug)]
pub struct Ask {
    pub url: Url,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The page that asks.
    pub from: Url,
    pub cookies: Cookies,
    /// The script does not need to read the answer (`no-cors`).
    pub blind: bool,
}

/// What came back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The script may only know that something came.
    pub opaque: bool,
}

/// Headers that are PRISM's to set.
fn is_ours(name: &str) -> bool {
    const OURS: &[&str] = &[
        "accept-charset",
        "accept-encoding",
        "access-control-request-headers",
        "access-control-request-method",
        "connection",
        "content-length",
        "cookie",
        "cookie2",
        "date",
        "dnt",
        "expect",
        "host",
        "keep-alive",
        "origin",
        "referer",
        "set-cookie",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
        "user-agent",
        "via",
    ];
    OURS.contains(&name) || name.starts_with("sec-") || name.starts_with("proxy-")
}

/// Whether a plain form could send this header too, so no site is
/// surprised by it.
fn is_plain(name: &str, value: &str) -> bool {
    match name {
        "accept" | "accept-language" | "content-language" => value.len() <= 128,
        "content-type" => {
            let kind = value.split(';').next().unwrap_or("").trim();
            [
                "application/x-www-form-urlencoded",
                "multipart/form-data",
                "text/plain",
            ]
            .iter()
            .any(|k| kind.eq_ignore_ascii_case(k))
        }
        _ => false,
    }
}

/// Headers of another site's answer that a script may always read.
const READABLE: &[&str] = &[
    "cache-control",
    "content-language",
    "content-length",
    "content-type",
    "expires",
    "last-modified",
    "pragma",
];

type Answer = http::Response<ureq::Body>;

fn header<'a>(answer: &'a Answer, name: &str) -> &'a str {
    let value = answer.headers().get(name);
    value.and_then(|v| v.to_str().ok()).unwrap_or("").trim()
}

/// Whether a comma-separated list has `word`, or is a star that counts.
fn lists(list: &str, word: &str, star: bool) -> bool {
    list.split(',')
        .map(str::trim)
        .any(|w| w.eq_ignore_ascii_case(word) || (star && w == "*"))
}

/// Whether an answer lets the page at `origin` read it.
fn allows(answer: &Answer, origin: &str, cookies: bool) -> bool {
    let to = header(answer, "access-control-allow-origin");
    match cookies {
        true => to == origin && header(answer, "access-control-allow-credentials") == "true",
        false => to == "*" || to == origin,
    }
}

impl Fetcher {
    /// Asks the web for what a script wants. An error is one the script
    /// only learns of as "it failed".
    pub fn ask(&self, ask: &Ask) -> Result<Reply, String> {
        let method = ask.method.to_ascii_uppercase();
        if matches!(method.as_str(), "CONNECT" | "TRACE" | "TRACK") {
            return Err(format!("{method} is not for scripts"));
        }
        let mut method =
            http::Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?;
        let (rules, agent) = {
            let way = self.way();
            (way.rules.clone(), way.agent.clone())
        };
        if let Route::Closed(why) = &rules.route {
            return Err(why.clone());
        }
        let origin = ask.from.origin();
        let named = origin.ascii_serialization();
        let headers: Vec<(String, String)> = (ask.headers.iter())
            .map(|(k, v)| (k.to_ascii_lowercase(), v.clone()))
            .filter(|(k, _)| !is_ours(k))
            .collect();
        let mut body = ask.body.clone();
        let mut url = ask.url.clone();
        let mut strayed = false;
        for _ in 0..=REDIRECTS {
            if !matches!(url.scheme(), "http" | "https") {
                return Err("scripts may only ask the web".into());
            }
            if is_private(&url) && !is_private(&ask.from) && ask.from.scheme() != "file" {
                return Err("a page may not ask the computer it is shown on".into());
            }
            if rules.bars(&url) {
                self.barred.fetch_add(1, Ordering::Relaxed);
                return Err("the shield is up against this address".into());
            }
            let own = url.origin() == origin && !strayed;
            let own_site = visit::same_site(&ask.from, &url);
            // Only cookies that are there make an answer private.
            let cookies = match ask.cookies {
                Cookies::Own if own => self.jar.header(&url),
                Cookies::Site if own_site => self.jar.header(&url),
                _ => None,
            };
            let simple = matches!(method.as_str(), "GET" | "HEAD" | "POST")
                && headers.iter().all(|(k, v)| is_plain(k, v));
            if !own && !simple {
                if ask.blind {
                    return Err("this needs the other site's leave".into());
                }
                let mut names: Vec<&str> = (headers.iter())
                    .filter(|(k, v)| !is_plain(k, v))
                    .map(|(k, _)| k.as_str())
                    .collect();
                names.sort_unstable();
                names.dedup();
                let mut first = http::Request::options(url.as_str())
                    .header("origin", &named)
                    .header("access-control-request-method", method.as_str());
                if !names.is_empty() {
                    first = first.header("access-control-request-headers", names.join(","));
                }
                let first = first.body(()).map_err(|e| e.to_string())?;
                let leave = agent.run(first).map_err(|e| e.to_string())?;
                let star = cookies.is_none();
                let methods = header(&leave, "access-control-allow-methods");
                let allowed = header(&leave, "access-control-allow-headers");
                let ok = leave.status().is_success()
                    && allows(&leave, &named, cookies.is_some())
                    && (matches!(method.as_str(), "GET" | "HEAD" | "POST")
                        || lists(methods, method.as_str(), star))
                    && names.iter().all(|n| {
                        lists(allowed, n, star && *n != "authorization")
                    });
                if !ok {
                    return Err("the other site did not allow it".into());
                }
            }
            let mut request = http::Request::builder()
                .method(method.clone())
                .uri(url.as_str());
            for (name, value) in &headers {
                // What proves who asks stays with whom it was meant for.
                if name != "authorization" || !strayed {
                    request = request.header(name, value);
                }
            }
            if !headers.iter().any(|(k, _)| k == "accept") {
                request = request.header("accept", "*/*");
            }
            if !own || !matches!(method.as_str(), "GET" | "HEAD") {
                request = request.header("origin", &named);
            }
            if rules.masked {
                request = request.header("sec-gpc", "1").header("dnt", "1");
            }
            let private = cookies.is_some();
            if let Some(cookies) = cookies {
                request = request.header("cookie", cookies);
            }
            let answer = match body.is_empty() && matches!(method.as_str(), "GET" | "HEAD") {
                true => agent.run(request.body(()).map_err(|e| e.to_string())?),
                false => agent.run(request.body(&body[..]).map_err(|e| e.to_string())?),
            };
            let mut answer = answer.map_err(|e| e.to_string())?;
            if ask.cookies != Cookies::Never && own_site {
                for set in answer.headers().get_all("set-cookie") {
                    self.jar.keep(set.to_str().unwrap_or(""), &url);
                }
            }
            let readable = own || allows(&answer, &named, private);
            if !readable && !ask.blind {
                return Err("the other site did not allow it".into());
            }
            let status = answer.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308)
                && !header(&answer, "location").is_empty()
            {
                let to = resolve(&url, header(&answer, "location"))
                    .ok_or("it leads to a place it may not")?;
                strayed |= to.origin() != url.origin() && !own;
                url = to;
                let changes = status == 303 && method != http::Method::HEAD
                    || matches!(status, 301 | 302) && method == http::Method::POST;
                if changes {
                    method = http::Method::GET;
                    body.clear();
                }
                continue;
            }
            url.set_fragment(None);
            if !readable {
                return Ok(Reply {
                    status: 0,
                    opaque: true,
                    ..Reply::default()
                });
            }
            let shown = header(&answer, "access-control-expose-headers").to_owned();
            let headers = (answer.headers().iter())
                .map(|(k, v)| (k.as_str().to_owned(), v))
                .filter(|(k, _)| !matches!(k.as_str(), "set-cookie" | "set-cookie2"))
                .filter(|(k, _)| {
                    own || READABLE.contains(&k.as_str()) || lists(&shown, k, !private)
                })
                .map(|(k, v)| (k, String::from_utf8_lossy(v.as_bytes()).into_owned()))
                .collect();
            let read = answer.body_mut().with_config().limit(MAX_BYTES);
            return Ok(Reply {
                status,
                url: url.into(),
                headers,
                body: read.read_to_vec().map_err(|e| e.to_string())?,
                opaque: false,
            });
        }
        Err("it leads from place to place without end".into())
    }

    /// The cookies a page at `url` may read.
    pub fn cookies(&self, url: &Url) -> String {
        self.jar.shown(url)
    }

    /// Keeps a cookie a script of the page at `url` made.
    pub fn set_cookie(&self, set: &str, url: &Url) {
        // One that says scripts may not read it is not a script's to make.
        let hidden = |p: &str| p.trim().eq_ignore_ascii_case("httponly");
        if !set.split(';').any(hidden) {
            self.jar.keep(set, url);
        }
    }

    /// What PRISM calls itself.
    pub fn agent_name(&self) -> &'static str {
        match self.way().rules.masked {
            true => crate::NOBODY,
            false => crate::AGENT,
        }
    }
}
