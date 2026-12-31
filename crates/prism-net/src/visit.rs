// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Going to a page, as against fetching a file for one: visits carry
//! cookies and send forms, so a site can know who has signed in.
//!
//! Cookies go only with visits, never with the files of a page, so no
//! company with a picture on many sites can follow anybody through them.
//! A form one site sends to another goes without them too: else any page
//! could act in the name of whoever reads it.

use crate::keep::Got;
use crate::{Fetcher, Rank, Resource, Url};
use cookie_store::{CookieStore, RawCookie};
use std::sync::{Mutex, MutexGuard};

/// A form to send in a visit's body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Form {
    /// Its `Content-Type`.
    pub kind: String,
    pub body: Vec<u8>,
}

/// Where to go, and with what.
#[derive(Clone, Debug)]
pub struct Visit {
    pub url: Url,
    pub form: Option<Form>,
    /// The page that sends the person there.
    pub from: Option<Url>,
}

impl From<Url> for Visit {
    fn from(url: Url) -> Visit {
        Visit {
            url,
            form: None,
            from: None,
        }
    }
}

/// The part of a name one owner has: `a.example.co.uk` is `example.co.uk`.
fn site(url: &Url) -> Option<&str> {
    let host = url.host_str()?;
    match url.host()? {
        url::Host::Domain(name) => Some(psl::domain_str(name).unwrap_or(host)),
        _ => Some(host),
    }
}

/// Whether both belong to the same owner, by their names, and are reached
/// the same way.
pub(crate) fn same_site(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme() && site(a).is_some() && site(a) == site(b)
}

#[derive(Default)]
pub(crate) struct Jar {
    store: Mutex<CookieStore>,
    /// What was put in, for one whose cookies are not to count yet.
    noted: Option<Mutex<Vec<(String, Url)>>>,
}

impl Jar {
    fn open(&self) -> MutexGuard<'_, CookieStore> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The `Cookie` header for a request to `url`.
    pub fn header(&self, url: &Url) -> Option<String> {
        let jar = self.open();
        let all: Vec<String> = (jar.get_request_values(url))
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        (!all.is_empty()).then(|| all.join("; "))
    }

    /// The cookies scripts may read, as `document.cookie` gives them.
    pub fn shown(&self, url: &Url) -> String {
        let jar = self.open();
        let all = jar.matches(url).into_iter();
        let all = all.filter(|c| c.http_only() != Some(true));
        let all: Vec<String> = all.map(|c| format!("{}={}", c.name(), c.value())).collect();
        all.join("; ")
    }

    /// Keeps a cookie the server at `url` set.
    pub fn keep(&self, set: &str, url: &Url) {
        if let Some(noted) = &self.noted {
            let mut noted = noted.lock().unwrap_or_else(|e| e.into_inner());
            noted.push((set.to_owned(), url.clone()));
        }
        let Ok(cookie) = RawCookie::parse(set.to_owned()) else {
            return;
        };
        // `Domain=com` would be sent to half the web.
        if let Some(domain) = cookie.domain() {
            let domain = domain.trim_start_matches('.').to_ascii_lowercase();
            if psl::domain_str(&domain).is_none() && url.host_str() != Some(&domain) {
                return;
            }
        }
        let _ = self.open().insert_raw(&cookie.into_owned(), url);
    }

    pub fn clear(&self) {
        self.open().clear();
    }

    /// One that is empty and notes what is put in.
    pub fn noting() -> Jar {
        Jar {
            noted: Some(Mutex::default()),
            ..Jar::default()
        }
    }

    /// What was put in one that notes it.
    pub fn noted(&self) -> Vec<(String, Url)> {
        let all = self
            .noted
            .as_ref()
            .map(|n| n.lock().unwrap_or_else(|e| e.into_inner()));
        all.map(|n| n.clone()).unwrap_or_default()
    }
}

impl Fetcher {
    /// Goes to a page. Its address keeps the part after `#` that was asked
    /// for, which servers never see.
    pub fn visit(&self, visit: &Visit) -> Result<Resource, String> {
        let mut file = self.go(visit)?;
        if file.url.fragment().is_none() {
            file.url.set_fragment(visit.url.fragment());
        }
        Ok(file)
    }

    fn go(&self, visit: &Visit) -> Result<Resource, String> {
        if visit.url.scheme() == "file" {
            return self.get(&visit.url);
        }
        // To a site that knows nobody, a page kept from before will do.
        let nobody = visit.form.is_none() && self.jar.header(&visit.url).is_none();
        if nobody && let Some(page) = self.early.take(&visit.url) {
            for (set, url) in &page.cookies {
                self.jar.keep(set, url);
            }
            return Ok(page.file);
        }
        let mut key = visit.url.clone();
        key.set_fragment(None);
        if !nobody {
            return match self.fetch(&visit.url, Some(visit), Rank::Sheet, None)? {
                Got::New(file, _) => Ok(file),
                Got::Same(_) => Err("the server sent nothing".into()),
            };
        }
        let had = match self.keep.find(&key, crate::SAME_PAGE, self.to_disk()) {
            Ok(kept) if !kept.cookies => return Ok(kept),
            Ok(_) => None,
            Err(had) => had.filter(|h| !h.file.cookies),
        };
        let mut got = self.fetch(&visit.url, Some(visit), Rank::Sheet, had.as_deref())?;
        // One that comes with a cookie is for one person.
        if let Got::New(file, terms) = &mut got
            && file.cookies
        {
            *terms = None;
        }
        self.keep.take(&key, had, got, self.to_disk())
    }

    fn shelf(&self) -> MutexGuard<'_, std::collections::HashMap<String, String>> {
        self.shelf.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What the scripts of a site kept (`localStorage`). It is kept as long
    /// as cookies are: until PRISM closes.
    pub fn kept(&self, site: &str) -> Option<String> {
        self.shelf().get(site).cloned()
    }

    /// The databases of a site.
    pub fn base(&self, site: &str) -> std::sync::Arc<Mutex<crate::Base>> {
        let mut all = self.bases.lock().unwrap_or_else(|e| e.into_inner());
        all.entry(site.into()).or_default().clone()
    }

    pub fn keep_for(&self, site: &str, all: &str) {
        self.shelf().insert(site.into(), all.into());
    }

    /// Forgets every file and cookie, and what sites kept: everybody is signed out
    /// everywhere.
    pub fn sign_out(&self) {
        self.keep.clear();
        self.forget_everybody();
    }

    pub(crate) fn forget_everybody(&self) {
        self.jar.clear();
        self.early.clear();
        self.shelf().clear();
        let mut bases = self.bases.lock().unwrap_or_else(|e| e.into_inner());
        bases.clear();
    }
}
