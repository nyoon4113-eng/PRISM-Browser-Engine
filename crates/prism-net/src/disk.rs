// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Files kept in a folder, so that a page seen yesterday need not be sent
//! again. Only what [`crate::keep`] keeps comes here: files that any visitor
//! gets, never one that was sent to somebody a site knows.
//!
//! One thread writes, so nobody waits for the disk. A file that cannot be
//! read, or says it is another, counts as not there.

use crate::Resource;
use crate::keep::{Kept, Terms};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

/// The most bytes in the folder; when there are more, the oldest go until
/// three quarters are left.
const MOST: u64 = 256 << 20;
/// Files that wait to be written. When there are more, they are not kept.
const WAITING: usize = 256;
/// What each file starts with, by its form.
const FORM: &str = "PRISM kept 1";

enum Job {
    /// What was asked for before a clearing is not written after it.
    Write(u64, PathBuf, Vec<u8>),
    Forget(PathBuf),
}

pub(crate) struct Disk {
    folder: PathBuf,
    jobs: SyncSender<Job>,
    /// How often everything was cleared.
    cleared: Arc<AtomicU64>,
}

fn name_of(url: &Url) -> String {
    // The address is in the file, so two with the same number do no harm.
    let mut h = DefaultHasher::new();
    url.as_str().hash(&mut h);
    format!("{:016x}", h.finish())
}

impl Disk {
    pub fn new(folder: PathBuf) -> Disk {
        let (jobs, todo) = sync_channel(WAITING);
        let cleared = Arc::<AtomicU64>::default();
        let (dir, count) = (folder.clone(), cleared.clone());
        // Without the thread nothing is written.
        let _ = std::thread::Builder::new()
            .name("disk".into())
            .spawn(move || work(&dir, &todo, &count));
        Disk {
            folder,
            jobs,
            cleared,
        }
    }

    pub fn read(&self, url: &Url) -> Option<Kept> {
        let all = fs::read(self.folder.join(name_of(url))).ok()?;
        unpack(url, &all)
    }

    pub fn write(&self, url: &Url, kept: &Kept) {
        let turn = self.cleared.load(Ordering::SeqCst);
        let path = self.folder.join(name_of(url));
        let _ = self.jobs.try_send(Job::Write(turn, path, pack(url, kept)));
    }

    pub fn forget(&self, url: &Url) {
        let _ = self.jobs.send(Job::Forget(self.folder.join(name_of(url))));
    }

    /// Deletes everything, and is done when it returns.
    pub fn clear(&self) {
        self.cleared.fetch_add(1, Ordering::SeqCst);
        for (path, ..) in files(&self.folder) {
            let _ = fs::remove_file(path);
        }
    }
}

/// The files in the folder, with their sizes and when they were written.
fn files(folder: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let all = fs::read_dir(folder).into_iter().flatten().flatten();
    all.filter_map(|f| {
        let about = f.metadata().ok().filter(|m| m.is_file())?;
        Some((f.path(), about.len(), about.modified().ok()?))
    })
    .collect()
}

fn work(folder: &Path, todo: &Receiver<Job>, cleared: &AtomicU64) {
    let _ = fs::create_dir_all(folder);
    let mut bytes = tidy(folder);
    while let Ok(job) = todo.recv() {
        match job {
            Job::Forget(path) => {
                let _ = fs::remove_file(path);
            }
            Job::Write(turn, path, all) => {
                // Nobody ever finds half a file.
                let half = path.with_extension("half");
                let put = fs::write(&half, &all).and_then(|()| {
                    match turn == cleared.load(Ordering::SeqCst) {
                        true => fs::rename(&half, &path),
                        false => fs::remove_file(&half),
                    }
                });
                if put.is_err() {
                    let _ = fs::remove_file(&half);
                }
                if turn != cleared.load(Ordering::SeqCst) {
                    let _ = fs::remove_file(&path);
                }
                bytes += all.len() as u64;
                if bytes > MOST {
                    bytes = tidy(folder);
                }
            }
        }
    }
}

/// Makes room if there is too much, and says how many bytes are left.
fn tidy(folder: &Path) -> u64 {
    let mut all = files(folder);
    let mut bytes = all.iter().map(|f| f.1).sum();
    if bytes > MOST {
        all.sort_by_key(|f| f.2);
        for (path, size, _) in all {
            if bytes <= MOST / 4 * 3 {
                break;
            }
            if fs::remove_file(path).is_ok() {
                bytes -= size;
            }
        }
    }
    bytes
}

/// A line for each thing about the file, an empty line, and the file.
fn pack(url: &Url, kept: &Kept) -> Vec<u8> {
    let (file, terms) = (&kept.file, &kept.terms);
    let came = kept.came.duration_since(UNIX_EPOCH).unwrap_or_default();
    // No line has a line break in it: addresses have none, and neither do
    // headers.
    let head = [
        FORM.to_owned(),
        url.to_string(),
        file.url.to_string(),
        file.status.to_string(),
        file.mime.clone(),
        file.charset.clone().unwrap_or_default(),
        u8::from(file.quiet).to_string(),
        came.as_secs().to_string(),
        terms.good_for.as_secs().to_string(),
        terms.tag.clone().unwrap_or_default(),
        terms.changed.clone().unwrap_or_default(),
        file.bytes.len().to_string(),
    ];
    let mut all = head.join("\n").into_bytes();
    all.extend(b"\n\n");
    all.extend(&file.bytes);
    all
}

fn unpack(url: &Url, all: &[u8]) -> Option<Kept> {
    let mut rest = all;
    let mut line = || {
        let at = rest.iter().position(|&b| b == b'\n')?;
        let (one, more) = rest.split_at(at);
        rest = &more[1..];
        std::str::from_utf8(one).ok()
    };
    if line()? != FORM || line()? != url.as_str() {
        return None;
    }
    let some = |s: &str| Some(s.to_owned()).filter(|s| !s.is_empty());
    let from = Url::parse(line()?).ok()?;
    let status = line()?.parse().ok()?;
    let (mime, charset) = (line()?.to_owned(), some(line()?));
    let quiet = line()? == "1";
    let came = UNIX_EPOCH.checked_add(Duration::from_secs(line()?.parse().ok()?))?;
    let good_for = Duration::from_secs(line()?.parse().ok()?);
    let (tag, changed) = (some(line()?), some(line()?));
    let length: usize = line()?.parse().ok()?;
    line().filter(|l| l.is_empty())?;
    if rest.len() != length {
        return None;
    }
    Some(Kept {
        file: Resource {
            url: from,
            status,
            mime,
            charset,
            bytes: rest.to_vec(),
            save_as: None,
            cookies: false,
            quiet,
        },
        came,
        terms: Terms {
            good_for,
            tag,
            changed,
        },
    })
}
