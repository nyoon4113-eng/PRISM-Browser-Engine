// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What makes a page show sooner: the files it names are asked for while the
//! page itself is still coming, and what it needs to show goes first.

use crate::{Fetcher, Url, resolve};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// How soon a file of a page is needed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rank {
    /// Before the page can show.
    Sheet,
    /// Before the page can do things.
    Script,
    /// Pictures and all else.
    Rest,
}

impl Rank {
    /// What servers are told of it (RFC 9218).
    pub(crate) fn header(self) -> &'static str {
        match self {
            Rank::Sheet => "u=0",
            Rank::Script => "u=2",
            Rank::Rest => "u=4, i",
        }
    }
}

/// How long scripts wait for the sheets that are on their way, at most:
/// many servers send all at once whatever one tells them.
const PATIENCE: Duration = Duration::from_millis(150);
/// Files asked for ahead of a page.
const MOST: usize = 24;

/// How many style sheets are on their way.
#[derive(Clone, Default)]
pub(crate) struct Sheets(Arc<(Mutex<usize>, Condvar)>);

pub(crate) struct Coming(Sheets);

impl Sheets {
    pub fn one(&self) -> Coming {
        *self.0.0.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        Coming(self.clone())
    }

    pub fn wait(&self) {
        let sheets = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self.0.1.wait_timeout_while(sheets, PATIENCE, |n| *n > 0);
    }
}

impl Drop for Coming {
    fn drop(&mut self) {
        *self.0.0.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        self.0.0.1.notify_all();
    }
}

/// Reads a page while it comes, for the files it names.
pub(crate) struct Ahead {
    net: Fetcher,
    base: Url,
    /// How far it was read.
    at: usize,
    asked: usize,
}

impl Ahead {
    pub fn new(net: Fetcher, base: Url) -> Ahead {
        Ahead {
            net,
            base,
            at: 0,
            asked: 0,
        }
    }

    /// `page` is all that has come of it.
    pub fn read(&mut self, page: &[u8]) {
        while let Some((tag, end)) = next_tag(page, self.at) {
            self.at = end;
            let attr = |name: &str| attribute(tag, name);
            let lower = |name: &str| attr(name).unwrap_or_default().trim().to_ascii_lowercase();
            let found = match name_of(tag) {
                "base" => {
                    if let Some(to) = attr("href").and_then(|h| resolve(&self.base, &h)) {
                        self.base = to;
                    }
                    None
                }
                "meta" => {
                    let policy = lower("name") == "referrer" && crate::is_quiet(&lower("content"));
                    if policy {
                        self.net = self.net.unnamed();
                    }
                    None
                }
                "link" => {
                    let rel = lower("rel");
                    let is = |w: &str| rel.split_ascii_whitespace().any(|r| r == w);
                    let shown = !matches!(&*lower("media"), "print" | "speech");
                    let sheet = is("stylesheet") && !is("alternate") && shown;
                    let sheet = sheet && attr("disabled").is_none();
                    attr("href").filter(|_| sheet).map(|h| (h, Rank::Sheet))
                }
                "script" => {
                    let kind = lower("type");
                    let classic = kind.is_empty() || kind.ends_with("javascript");
                    let runs = classic && attr("nomodule").is_none();
                    attr("src").filter(|_| runs).map(|h| (h, Rank::Script))
                }
                _ => None,
            };
            if let Some((link, rank)) = found.filter(|f| !f.0.trim().is_empty())
                && let Some(url) = resolve(&self.base, &link)
                && self.asked < MOST
            {
                self.asked += 1;
                let net = self.net.clone();
                let coming = (rank == Rank::Sheet).then(|| net.sheets.one());
                let ask = move || {
                    net.get_as(&url, rank);
                    drop(coming);
                };
                // Without a thread for it, it is asked for later.
                let _ = std::thread::Builder::new().name("ahead".into()).spawn(ask);
            }
        }
    }
}

/// The next whole tag from `at` on that is not in a comment or in a script
/// or style, without its `<` and `>`, and where it ends.
fn next_tag(page: &[u8], mut at: usize) -> Option<(&str, usize)> {
    let find = |from: usize, what: &[u8]| {
        let rest = page.get(from..)?;
        let found = rest
            .windows(what.len())
            .position(|w| w.eq_ignore_ascii_case(what));
        found.map(|i| from + i)
    };
    loop {
        let open = at + page.get(at..)?.iter().position(|&b| b == b'<')?;
        let rest = &page[open..];
        if rest.starts_with(b"<!--") {
            at = find(open + 4, b"-->")? + 3;
            continue;
        }
        // A `>` inside quotes does not end it.
        let mut quote = None;
        let end = rest.iter().position(|&b| match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
                false
            }
            None => {
                if matches!(b, b'"' | b'\'') {
                    quote = Some(b);
                }
                b == b'>'
            }
        })?;
        let Ok(tag) = std::str::from_utf8(&rest[1..end]) else {
            at = open + 1;
            continue;
        };
        let end = open + end + 1;
        // What is in these is not HTML. The tag itself is read once all of
        // it is there.
        let close: &[u8] = match name_of(tag) {
            "script" => b"</script",
            "style" => b"</style",
            _ => b"",
        };
        let end = match close {
            b"" => end,
            _ => find(end, close)?,
        };
        return Some((tag, end));
    }
}

fn name_of(tag: &str) -> &str {
    let name = tag.split(|c: char| c.is_ascii_whitespace() || c == '/');
    let name = name.into_iter().next().unwrap_or("");
    ["base", "link", "meta", "script", "style"]
        .into_iter()
        .find(|n| n.eq_ignore_ascii_case(name))
        .unwrap_or("")
}

/// The value of an attribute, empty if it has none.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let space = |c: char| c.is_ascii_whitespace() || c == '/';
    let mut rest = tag.split_once(space)?.1;
    loop {
        rest = rest.trim_start_matches(space);
        if rest.is_empty() {
            return None;
        }
        let end = rest.find(|c| space(c) || c == '=').unwrap_or(rest.len());
        let own = &rest[..end];
        rest = rest[end..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''));
            (value, rest) = match quote {
                Some(q) => after[1..].split_once(q)?,
                None => {
                    let end = after.find(|c: char| c.is_ascii_whitespace());
                    after.split_at(end.unwrap_or(after.len()))
                }
            };
        }
        if own.eq_ignore_ascii_case(name) {
            return Some(value.replace("&amp;", "&"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_found_as_they_come() {
        let page =
            b"<!-- <link a> --><head><script>'<link b>'</script><link rel=x href='a>b'><style>";
        let mut at = 0;
        let mut names = Vec::new();
        while let Some((tag, end)) = next_tag(page, at) {
            names.push(tag);
            at = end;
        }
        assert_eq!(
            names,
            ["head", "script", "/script", "link rel=x href='a>b'"]
        );
        assert_eq!(attribute(names[3], "HREF").as_deref(), Some("a>b"));
        assert_eq!(attribute(names[3], "rel").as_deref(), Some("x"));
        assert_eq!(
            attribute("script src = \"a&amp;b\" async", "src").as_deref(),
            Some("a&b")
        );
        assert_eq!(
            attribute("script async src=a", "async").as_deref(),
            Some("")
        );
        assert_eq!(attribute("script data-src=a", "src"), None);
    }
}
