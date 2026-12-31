// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Scripts read before they are needed. What the parser makes of a script
//! belongs to no engine and never changes, so any thread can make it while
//! the page does something else ([`Ahead`]), and a script that was read
//! for one page is ready for the next.

use crate::ast::{Function, Stmt};
use crate::compiler::note_names;
use crate::lexer::SyntaxError;
use crate::parser::{Module, parse, parse_function, parse_module};
use std::hash::{BuildHasher, RandomState};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};

type Read<T> = Result<Arc<T>, SyntaxError>;

/// A script as the parser reads it.
#[derive(Clone)]
enum Parsed {
    Script(Read<Vec<Stmt>>),
    Module(Read<Module>),
    Function(Read<Function>),
}

#[derive(Clone, Copy, PartialEq)]
enum As {
    Script,
    Module,
    Function,
}

/// The most text of scripts that are kept read, and the most of one. What
/// is made of it takes many times that much memory.
const MOST: usize = 6 << 20;
const MOST_ONE: usize = 3 << 20;
/// Shorter ones are read again in no time.
const LEAST: usize = 1 << 10;

#[derive(Default)]
struct Desk {
    parsed: Mutex<Option<Parsed>>,
    done: Condvar,
    /// Somebody reads it, or did.
    taken: AtomicBool,
}

/// How many scripts are read ahead right now. One core is left to the page.
static READING: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

/// A place among those who read ahead.
struct Place;

impl Place {
    fn take() -> Place {
        static PLACES: LazyLock<usize> = LazyLock::new(|| {
            let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
            (cores - 1).max(1)
        });
        let places = *PLACES;
        let reading = READING.0.lock().unwrap_or_else(|e| e.into_inner());
        let reading = READING.1.wait_while(reading, |n| *n >= places);
        *reading.unwrap_or_else(|e| e.into_inner()) += 1;
        Place
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        *READING.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        READING.1.notify_one();
    }
}

struct Kept {
    hash: u64,
    what: As,
    source: Arc<str>,
    desk: Arc<Desk>,
    /// When it was last wanted, in turns of the shelf.
    wanted: u64,
    /// Made ahead, and nobody has asked for it yet.
    ahead: bool,
}

#[derive(Default)]
struct Shelf {
    kept: Vec<Kept>,
    turn: u64,
}

static SHELF: Mutex<Shelf> = Mutex::new(Shelf { kept: Vec::new(), turn: 0 });
static HASH: LazyLock<RandomState> = LazyLock::new(RandomState::new);

fn shelf() -> MutexGuard<'static, Shelf> {
    SHELF.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shelf {
    fn find(&mut self, hash: u64, what: As, source: &str) -> Option<usize> {
        let same = |k: &Kept| k.hash == hash && k.what == what && *k.source == *source;
        self.kept.iter().position(same)
    }

    /// Lets go of those not wanted for the longest. Those made ahead stay
    /// until they are asked for, or many more were.
    fn tidy(&mut self) {
        let turn = self.turn;
        let old = |k: &Kept| !k.ahead || turn - k.wanted > 500;
        self.kept.retain(|k| k.source.len() <= MOST_ONE || !old(k));
        loop {
            let size: usize = self.kept.iter().filter(|k| old(k)).map(|k| k.source.len()).sum();
            if size <= MOST {
                return;
            }
            let oldest = self.kept.iter().enumerate().filter(|(_, k)| old(k));
            let Some((at, _)) = oldest.min_by_key(|(_, k)| k.wanted) else { return };
            self.kept.swap_remove(at);
        }
    }
}

/// Puts what was made on the desk, even if making it panicked, so that no one
/// waits forever.
struct Done<'a>(&'a Desk, Option<Parsed>);

impl Drop for Done<'_> {
    fn drop(&mut self) {
        let failed = || {
            let message = "it could not be read".into();
            Parsed::Script(Err(SyntaxError { message, line: 1, col: 1 }))
        };
        let parsed = self.1.take().unwrap_or_else(failed);
        *self.0.parsed.lock().unwrap_or_else(|e| e.into_inner()) = Some(parsed);
        self.0.done.notify_all();
    }
}

fn get(source: &str, what: As, make: impl FnOnce() -> Parsed) -> Parsed {
    if source.len() < LEAST {
        return make();
    }
    let hash = HASH.hash_one(source);
    let mut all = shelf();
    all.turn += 1;
    let turn = all.turn;
    if let Some(at) = all.find(hash, what, source) {
        let kept = &mut all.kept[at];
        kept.wanted = turn;
        kept.ahead = false;
        let desk = kept.desk.clone();
        all.tidy();
        drop(all);
        if !desk.taken.swap(true, Ordering::AcqRel) {
            let mut done = Done(&desk, None);
            let made = make();
            done.1 = Some(made.clone());
            return made;
        }
        let parsed = desk.parsed.lock().unwrap_or_else(|e| e.into_inner());
        let parsed = desk.done.wait_while(parsed, |p| p.is_none());
        let parsed = parsed.unwrap_or_else(|e| e.into_inner());
        return parsed.clone().expect("it is done");
    }
    let desk = Arc::new(Desk { taken: AtomicBool::new(true), ..Desk::default() });
    let source = Arc::from(source);
    all.kept.push(Kept { hash, what, source, desk: desk.clone(), wanted: turn, ahead: false });
    all.tidy();
    drop(all);
    let mut done = Done(&desk, None);
    let made = make();
    done.1 = Some(made.clone());
    made
}

fn lost<T>() -> Read<T> {
    Err(SyntaxError { message: "it could not be read".into(), line: 1, col: 1 })
}

fn read_script(source: &str) -> Parsed {
    Parsed::Script(parse(source).map(Arc::new))
}

fn read_module(source: &str) -> Parsed {
    Parsed::Module(parse_module(source).map(Arc::new))
}

/// A script that will be read by the thread that holds this. Whoever wants
/// it from now on waits for that.
#[must_use]
pub struct Ahead {
    source: Arc<str>,
    module: bool,
    desk: Arc<Desk>,
}

impl Ahead {
    /// `None` if there is nothing to do: it is short, or was read before.
    pub fn new(source: &str, module: bool) -> Option<Ahead> {
        if source.len() < LEAST {
            return None;
        }
        let what = if module { As::Module } else { As::Script };
        let hash = HASH.hash_one(source);
        let mut all = shelf();
        all.turn += 1;
        if all.find(hash, what, source).is_some() {
            return None;
        }
        let desk = Arc::<Desk>::default();
        let source: Arc<str> = source.into();
        let wanted = all.turn;
        all.kept.push(Kept {
            hash,
            what,
            source: source.clone(),
            desk: desk.clone(),
            wanted,
            ahead: true,
        });
        all.tidy();
        Some(Ahead { source, module, desk })
    }

    /// Reads it. The parser needs room: 16 MB of stack are enough.
    pub fn read(self) {
        let _place = Place::take();
        // Who wants it now does not wait for a place.
        if self.desk.taken.swap(true, Ordering::AcqRel) {
            return;
        }
        crate::regex::compile_all_in(|| {
            let mut done = Done(&self.desk, None);
            done.1 = Some(match self.module {
                true => read_module(&self.source),
                false => read_script(&self.source),
            });
            match &done.1 {
                Some(Parsed::Script(Ok(script))) => note_names(script),
                Some(Parsed::Module(Ok(module))) => note_names(&module.function.body),
                _ => {}
            }
        });
    }
}

pub(crate) fn script(source: &str) -> Read<Vec<Stmt>> {
    match get(source, As::Script, || read_script(source)) {
        Parsed::Script(read) => read,
        _ => lost(),
    }
}

pub(crate) fn module(source: &str) -> Read<Module> {
    match get(source, As::Module, || read_module(source)) {
        Parsed::Module(read) => read,
        _ => lost(),
    }
}

/// A function of its parameters and body, as `new Function` is given them.
pub(crate) fn function(params: &str, body: &str) -> Read<Function> {
    let source = format!("({params}\n) {{\n{body}\n}}");
    let read = || Parsed::Function(parse_function(&source));
    match get(&source, As::Function, read) {
        Parsed::Function(read) => read,
        _ => lost(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_is_read_once() {
        let source = format!("var a = 1; /* {} */", "x".repeat(LEAST));
        Ahead::new(&source, false).expect("a new one").read();
        assert!(Ahead::new(&source, false).is_none());
        let first = script(&source).expect("reads");
        let again = script(&source).expect("reads");
        assert!(Arc::ptr_eq(&first, &again));
        assert!(!module(&source).expect("reads").function.body.is_empty());
        let wrong = format!("var = 1; /* {} */", "x".repeat(LEAST));
        Ahead::new(&wrong, false).expect("a new one").read();
        assert_eq!(script(&wrong).err(), parse(&wrong).err());
    }
}
