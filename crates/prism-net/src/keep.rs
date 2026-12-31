// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Files kept in memory, so none is fetched twice without need: those their
//! server says may be kept, for as long as it says, and one that is on its
//! way when someone else asks for it. Of one that is no longer good its
//! server is asked whether it changed, and sends it again only then.

use crate::Resource;
use crate::disk::Disk;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime};
use url::Url;

/// The most bytes kept, and the most for one file.
const MOST: usize = 64 << 20;
const MOST_ONE: usize = 8 << 20;
/// Nothing is kept longer than this without asking, whatever its server
/// says.
const LONGEST: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// The longest a file is kept whose server does not say how long.
const GUESSED: Duration = Duration::from_secs(24 * 60 * 60);

type Answer = Result<Resource, String>;

/// How long an answer may be kept, and how to ask whether it changed.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Terms {
    pub good_for: Duration,
    /// Its `ETag`.
    pub tag: Option<String>,
    /// Its `Last-Modified`.
    pub changed: Option<String>,
}

impl Terms {
    /// What the headers of an answer say. `None` if it may not be kept.
    pub fn of<'h>(header: impl Fn(&str) -> Option<&'h str>) -> Option<Terms> {
        let date = |name: &str| httpdate::parse_http_date(header(name)?).ok();
        let mut fresh = None;
        for part in header("cache-control").unwrap_or("").split(',') {
            let part = part.trim().to_ascii_lowercase();
            match part.split_once('=') {
                None if part == "no-store" => return None,
                // It must be asked for each time.
                None if part == "no-cache" => {
                    fresh = Some(0);
                    break;
                }
                Some(("max-age", n)) => fresh = Some(n.trim_matches('"').parse().unwrap_or(0)),
                _ => {}
            }
        }
        let (now, most) = (date("date"), LONGEST);
        let age: u64 = (header("age").and_then(|a| a.trim().parse().ok())).unwrap_or(0);
        let good_for = match (fresh, header("expires")) {
            (Some(n), _) => Duration::from_secs(n),
            (None, Some(_)) => (date("expires").zip(now))
                .and_then(|(until, now)| until.duration_since(now).ok())
                .unwrap_or_default(),
            // What did not change for long will not change soon: a tenth of
            // that time, as RFC 9111 has it (section 4.2.2).
            (None, None) => (date("last-modified").zip(now))
                .and_then(|(changed, now)| now.duration_since(changed).ok())
                .map_or(Duration::ZERO, |d| (d / 10).min(GUESSED)),
        };
        Some(Terms {
            good_for: good_for.min(most).saturating_sub(Duration::from_secs(age)),
            tag: header("etag").map(str::to_owned),
            changed: header("last-modified").map(str::to_owned),
        })
    }
}

#[derive(Clone)]
pub(crate) struct Kept {
    pub file: Resource,
    pub came: SystemTime,
    pub terms: Terms,
}

impl Kept {
    /// Whether it is still good, or came less than `least` ago.
    fn good(&self, least: Duration) -> bool {
        // One from the future came before the clock was set.
        let age = self.came.elapsed().unwrap_or(Duration::MAX);
        age < self.terms.good_for.max(least)
    }

    /// Whether its server can say that it did not change.
    fn can_ask(&self) -> bool {
        self.terms.tag.is_some() || self.terms.changed.is_some()
    }
}

/// What a server gave.
pub(crate) enum Got {
    New(Resource, Option<Terms>),
    /// The file that is kept did not change.
    Same(Terms),
}

#[derive(Default)]
struct Shelf {
    kept: HashMap<Url, Kept>,
    bytes: usize,
    coming: HashMap<Url, Arc<Flight>>,
}

/// A file on its way.
#[derive(Default)]
struct Flight {
    answer: Mutex<Option<Answer>>,
    landed: Condvar,
}

#[derive(Default)]
pub(crate) struct Keep {
    shelf: Mutex<Shelf>,
    disk: OnceLock<Disk>,
}

/// Lands a flight even if fetching it panicked, so no one waits forever.
struct Landing<'a> {
    keep: &'a Keep,
    url: &'a Url,
    flight: Arc<Flight>,
    answer: Answer,
}

impl Drop for Landing<'_> {
    fn drop(&mut self) {
        self.keep.all().coming.remove(self.url);
        let answer = std::mem::replace(&mut self.answer, Err(String::new()));
        *self.flight.answer.lock().unwrap_or_else(|e| e.into_inner()) = Some(answer);
        self.flight.landed.notify_all();
    }
}

impl Keep {
    fn all(&self) -> MutexGuard<'_, Shelf> {
        self.shelf.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Keeps files in `folder` too, for when PRISM is opened again.
    pub fn use_folder(&self, folder: PathBuf) {
        let _ = self.disk.set(Disk::new(folder));
    }

    /// Lets go of what is in memory.
    pub fn empty(&self) {
        let mut shelf = self.all();
        shelf.kept.clear();
        shelf.bytes = 0;
    }

    /// Lets go of everything.
    pub fn clear(&self) {
        self.empty();
        if let Some(disk) = self.disk.get() {
            disk.clear();
        }
    }

    /// What is kept of `url`, good or not.
    fn had(&self, url: &Url, disk: bool) -> Option<Kept> {
        if let Some(kept) = self.all().kept.get(url) {
            return Some(kept.clone());
        }
        let kept = self.disk.get().filter(|_| disk)?.read(url)?;
        self.shelve(url, kept.clone());
        Some(kept)
    }

    /// The kept file at `url`, if it is still good or came less than `least`
    /// ago; otherwise the one to ask its server about, if it can say.
    pub fn find(
        &self,
        url: &Url,
        least: Duration,
        disk: bool,
    ) -> Result<Resource, Option<Box<Kept>>> {
        match self.had(url, disk) {
            Some(kept) if kept.good(least) => Ok(kept.file),
            had => Err(had.filter(Kept::can_ask).map(Box::new)),
        }
    }

    /// What to give for what a server gave, which is kept if it may be.
    pub fn take(&self, url: &Url, had: Option<Box<Kept>>, got: Got, disk: bool) -> Answer {
        let (file, terms) = match (got, had) {
            (Got::New(file, terms), _) => (file, terms),
            (Got::Same(terms), Some(had)) => {
                // What it does not say again stays as it was.
                let terms = Terms {
                    tag: terms.tag.or(had.terms.tag),
                    changed: terms.changed.or(had.terms.changed),
                    ..terms
                };
                (had.file, Some(terms))
            }
            (Got::Same(_), None) => return Err("the server sent nothing".into()),
        };
        if let Some(terms) = terms
            && file.ok()
        {
            let kept = Kept {
                file: file.clone(),
                came: SystemTime::now(),
                terms,
            };
            let lasts = !kept.terms.good_for.is_zero() || kept.can_ask();
            if disk
                && lasts
                && !file.cookies
                && let Some(disk) = self.disk.get()
            {
                disk.write(url, &kept);
            }
            self.shelve(url, kept);
        }
        Ok(file)
    }

    /// The file at `url`: the kept one if it is still good or came less than
    /// `least` ago, and otherwise what `fetch` gives, which hears of the one
    /// that is kept.
    pub fn get(
        &self,
        url: &Url,
        least: Duration,
        disk: bool,
        fetch: impl FnOnce(Option<&Kept>) -> Result<Got, String>,
    ) -> Answer {
        let mut shelf = self.all();
        if let Some(k) = shelf.kept.get(url)
            && k.good(least)
        {
            return Ok(k.file.clone());
        }
        if let Some(flight) = shelf.coming.get(url).cloned() {
            drop(shelf);
            let answer = flight.answer.lock().unwrap_or_else(|e| e.into_inner());
            let landed = flight.landed.wait_while(answer, |a| a.is_none());
            let answer = landed.unwrap_or_else(|e| e.into_inner());
            return answer.clone().expect("it landed");
        }
        let flight = Arc::<Flight>::default();
        shelf.coming.insert(url.clone(), flight.clone());
        drop(shelf);
        let mut landing = Landing {
            keep: self,
            url,
            flight,
            answer: Err("it could not be fetched".into()),
        };
        landing.answer = match self.find(url, least, disk) {
            Ok(file) => Ok(file),
            Err(had) => fetch(had.as_deref()).and_then(|got| self.take(url, had, got, disk)),
        };
        landing.answer.clone()
    }

    pub fn forget(&self, url: &Url) {
        let mut shelf = self.all();
        if let Some(old) = shelf.kept.remove(url) {
            shelf.bytes -= old.file.bytes.len();
        }
        drop(shelf);
        if let Some(disk) = self.disk.get() {
            disk.forget(url);
        }
    }

    fn shelve(&self, url: &Url, new: Kept) {
        if new.file.bytes.len() > MOST_ONE {
            return;
        }
        let mut shelf = self.all();
        let shelf = &mut *shelf;
        if let Some(old) = shelf.kept.remove(url) {
            shelf.bytes -= old.file.bytes.len();
        }
        shelf.bytes += new.file.bytes.len();
        shelf.kept.insert(url.clone(), new);
        while shelf.bytes > MOST {
            let oldest = shelf.kept.iter().min_by_key(|(_, k)| k.came);
            let Some(url) = oldest.map(|(u, _)| u.clone()) else {
                break;
            };
            if let Some(old) = shelf.kept.remove(&url) {
                shelf.bytes -= old.file.bytes.len();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_say_how_long() {
        let terms = |all: &[(&str, &'static str)]| {
            Terms::of(|name| Some(all.iter().find(|h| h.0 == name)?.1))
        };
        let secs = |all: &[(&str, &'static str)]| terms(all).map(|t| t.good_for.as_secs());
        let control = |c| secs(&[("cache-control", c)]);
        assert_eq!(secs(&[]), Some(0));
        assert_eq!(control("public, Max-Age=60"), Some(60));
        assert_eq!(control("no-cache, max-age=60"), Some(0));
        assert_eq!(control("max-age=60, no-cache"), Some(0));
        assert_eq!(control("max-age=60, no-store"), None);
        assert_eq!(control("max-age=999999999"), Some(LONGEST.as_secs()));
        assert_eq!(control("max-age=x"), Some(0));
        let aged = |age| secs(&[("cache-control", "max-age=60"), ("age", age)]);
        assert_eq!((aged("50"), aged("90")), (Some(10), Some(0)));
        // By dates, if that is all there is.
        let now = ("date", "Sun, 06 Nov 1994 08:49:37 GMT");
        let until = ("expires", "Sun, 06 Nov 1994 08:50:37 GMT");
        assert_eq!(secs(&[now, until]), Some(60));
        assert_eq!(secs(&[now, ("expires", "0")]), Some(0));
        assert_eq!(secs(&[now, until, ("cache-control", "max-age=5")]), Some(5));
        let changed = ("last-modified", "Sun, 06 Nov 1994 08:39:37 GMT");
        assert_eq!(secs(&[now, changed]), Some(60));
        assert_eq!(
            secs(&[now, changed, ("cache-control", "no-cache")]),
            Some(0)
        );
        let all = terms(&[changed, ("etag", "\"a\"")]).expect("may be kept");
        assert_eq!(
            (all.tag.as_deref(), all.changed.as_deref()),
            (Some("\"a\""), Some(changed.1))
        );
    }

    #[test]
    fn the_shelf_does_not_grow_without_end() {
        let keep = Keep::default();
        let terms = Terms {
            good_for: Duration::from_secs(999),
            ..Terms::default()
        };
        for i in 0..20 {
            let url = Url::parse(&format!("http://a/{i}")).unwrap();
            let bytes = vec![0; MOST_ONE];
            let file = Resource {
                save_as: None,
                cookies: false,
                quiet: false,
                url: url.clone(),
                status: 200,
                mime: String::new(),
                charset: None,
                bytes,
            };
            let new = Got::New(file, Some(terms.clone()));
            keep.get(&url, Duration::ZERO, true, |_| Ok(new)).unwrap();
        }
        let shelf = keep.all();
        assert!(shelf.bytes <= MOST);
        assert_eq!(shelf.kept.len(), 8);
        assert!(shelf.kept.contains_key(&Url::parse("http://a/19").unwrap()));
    }
}
