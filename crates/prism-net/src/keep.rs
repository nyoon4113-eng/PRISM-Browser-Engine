// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Files kept in memory, so none is fetched twice without need: those their
//! server says may be kept, for as long as it says, and one that is on its
//! way when someone else asks for it.

use crate::Resource;
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use url::Url;

/// The most bytes kept, and the most for one file.
const MOST: usize = 64 << 20;
const MOST_ONE: usize = 8 << 20;
/// Nothing is kept longer than this, whatever its server says.
const LONGEST: Duration = Duration::from_secs(24 * 60 * 60);

type Answer = Result<Resource, String>;

/// How long an answer may be kept, by its `Cache-Control`. `None` if it may
/// not be kept at all.
pub(crate) fn keep_for(control: &str, age: Option<&str>) -> Option<Duration> {
    let mut fresh = 0;
    for part in control.to_ascii_lowercase().split(',').map(str::trim) {
        match part.split_once('=') {
            None if part == "no-store" => return None,
            // It must be asked for each time.
            None if part == "no-cache" => return Some(Duration::ZERO),
            Some(("max-age", n)) => fresh = n.trim_matches('"').parse().unwrap_or(0),
            _ => {}
        }
    }
    let age = age.and_then(|a| a.trim().parse().ok()).unwrap_or(0);
    Some(Duration::from_secs(u64::saturating_sub(fresh, age)).min(LONGEST))
}

struct Kept {
    file: Resource,
    came: Instant,
    good_for: Duration,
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
pub(crate) struct Keep(Mutex<Shelf>);

/// Lands a flight even if fetching it panicked, so no one waits forever.
struct Landing<'a> {
    keep: &'a Keep,
    url: &'a Url,
    flight: Arc<Flight>,
    answer: Answer,
}

impl Drop for Landing<'_> {
    fn drop(&mut self) {
        self.keep.shelf().coming.remove(self.url);
        let answer = std::mem::replace(&mut self.answer, Err(String::new()));
        *self.flight.answer.lock().unwrap_or_else(|e| e.into_inner()) = Some(answer);
        self.flight.landed.notify_all();
    }
}

impl Keep {
    fn shelf(&self) -> MutexGuard<'_, Shelf> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Lets go of everything.
    pub fn clear(&self) {
        let mut shelf = self.shelf();
        shelf.kept.clear();
        shelf.bytes = 0;
    }

    /// The kept file at `url`, if it is still good or came less than `least`
    /// ago.
    pub fn find(&self, url: &Url, least: Duration) -> Option<Resource> {
        let shelf = self.shelf();
        let kept = shelf.kept.get(url)?;
        (kept.came.elapsed() < kept.good_for.max(least)).then(|| kept.file.clone())
    }

    /// The file at `url`: the kept one if it is still good or came less than
    /// `least` ago, and otherwise what `fetch` gives, which also says how
    /// long it may be kept.
    pub fn get(
        &self,
        url: &Url,
        least: Duration,
        fetch: impl FnOnce() -> Result<(Resource, Option<Duration>), String>,
    ) -> Answer {
        let mut shelf = self.shelf();
        if let Some(k) = shelf.kept.get(url)
            && k.came.elapsed() < k.good_for.max(least)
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
        let got = fetch();
        if let Ok((file, Some(good_for))) = &got
            && file.ok()
        {
            self.put(url, file, *good_for);
        }
        landing.answer = got.map(|(file, _)| file);
        landing.answer.clone()
    }

    pub fn forget(&self, url: &Url) {
        let mut shelf = self.shelf();
        if let Some(old) = shelf.kept.remove(url) {
            shelf.bytes -= old.file.bytes.len();
        }
    }

    pub fn put(&self, url: &Url, file: &Resource, good_for: Duration) {
        if file.bytes.len() > MOST_ONE {
            return;
        }
        let mut shelf = self.shelf();
        let shelf = &mut *shelf;
        if let Some(old) = shelf.kept.remove(url) {
            shelf.bytes -= old.file.bytes.len();
        }
        shelf.bytes += file.bytes.len();
        let kept = Kept {
            file: file.clone(),
            came: Instant::now(),
            good_for,
        };
        shelf.kept.insert(url.clone(), kept);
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
        let secs = |c, a| keep_for(c, a).map(|d| d.as_secs());
        assert_eq!(secs("", None), Some(0));
        assert_eq!(secs("public, Max-Age=60", None), Some(60));
        assert_eq!(secs("max-age=60", Some("50")), Some(10));
        assert_eq!(secs("max-age=60", Some("90")), Some(0));
        assert_eq!(secs("no-cache, max-age=60", None), Some(0));
        assert_eq!(secs("max-age=60, no-store", None), None);
        assert_eq!(secs("max-age=999999999", None), Some(LONGEST.as_secs()));
        assert_eq!(secs("max-age=x", None), Some(0));
    }

    #[test]
    fn the_shelf_does_not_grow_without_end() {
        let keep = Keep::default();
        let day = Some(Duration::from_secs(999));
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
            keep.get(&url, Duration::ZERO, || Ok((file, day))).unwrap();
        }
        let shelf = keep.shelf();
        assert!(shelf.bytes <= MOST);
        assert_eq!(shelf.kept.len(), 8);
        assert!(shelf.kept.contains_key(&Url::parse("http://a/19").unwrap()));
    }
}
