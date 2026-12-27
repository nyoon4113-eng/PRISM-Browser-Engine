// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Regular expressions, matched by [`crate::spark`], or by the `regress`
//! crate where that cannot. What scripts see
//! of them (`exec` results, `replace`, `split`) is made here and in the
//! library.

use crate::builtins::{arg, flat_string};
use crate::engine::{Engine, ErrKind, Throw};
use crate::heap::*;
use crate::spark::Spark;
use crate::value::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex};

type Got = Result<Value, Throw>;

pub(crate) struct Regex {
    pub source: String,
    pub flags: String,
    program: Program,
    /// The names of its groups, and which group each is.
    names: Arc<[(String, usize)]>,
    unicode: bool,
}

/// What matches a pattern.
#[derive(Clone)]
pub(crate) enum Program {
    Spark(Arc<Spark>),
    Regress(Arc<regress::Regex>),
}

/// One made before: a literal in a loop is not compiled every time.
pub(crate) type Made = (Program, Arc<[(String, usize)]>);

/// Those made for any page, by pattern and flags: the next page has mostly
/// the same.
static SHELF: LazyLock<Mutex<HashMap<(String, String), Made>>> = LazyLock::new(Mutex::default);
/// The most of them kept.
const MOST: usize = 8192;

thread_local! {
    /// The literals the parser met on this thread, if somebody wants them.
    static MET: RefCell<Option<Vec<(String, String)>>> = const { RefCell::new(None) };
}

/// The parser met a literal.
pub(crate) fn met(body: &str, flags: &str) {
    MET.with_borrow_mut(|met| {
        if let Some(met) = met {
            met.push((body.into(), flags.into()));
        }
    });
}

/// Does `read`, and then compiles the literals it met.
pub(crate) fn compile_all_in<T>(read: impl FnOnce() -> T) -> T {
    MET.set(Some(Vec::new()));
    let done = read();
    for key in MET.take().unwrap_or_default() {
        // A wrong one is an error where the script runs it.
        let _ = compile(&key);
    }
    done
}

fn compile(key: &(String, String)) -> Result<Made, regress::Error> {
    let shelf = || SHELF.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(made) = shelf().get(key) {
        return Ok(made.clone());
    }
    let program = match Spark::new(&key.0, &key.1) {
        Some(s) => Program::Spark(Arc::new(s)),
        None => Program::Regress(Arc::new(regress::Regex::with_flags(&key.0, &*key.1)?)),
    };
    let made: Made = (program, groups(&key.0).1.into());
    let mut shelf = shelf();
    if shelf.len() >= MOST {
        shelf.clear();
    }
    shelf.insert(key.clone(), made.clone());
    Ok(made)
}

/// How many groups a pattern has, and the named ones, by the order of
/// their brackets.
fn groups(source: &str) -> (usize, Vec<(String, usize)>) {
    let c: Vec<char> = source.chars().collect();
    let (mut out, mut n, mut i, mut class) = (Vec::new(), 0, 0, false);
    while i < c.len() {
        match c[i] {
            '\\' => i += 1,
            '[' => class = true,
            ']' => class = false,
            '(' if !class => {
                if c.get(i + 1) != Some(&'?') {
                    n += 1;
                } else if c.get(i + 2) == Some(&'<') && !matches!(c.get(i + 3), Some('=' | '!')) {
                    n += 1;
                    let name = c[i + 3..].iter().take_while(|&&c| c != '>').collect();
                    out.push((name, n));
                }
            }
            _ => {}
        }
        i += 1;
    }
    (n, out)
}

/// Where each group of a match starts and ends.
type Groups = Vec<Option<(usize, usize)>>;

impl Engine {
    pub(crate) fn new_regex(&mut self, source: &str, flags: &str) -> Got {
        let bad = |vm: &mut Engine, why: &str| {
            let what = format!("Invalid regular expression: /{source}/{flags}: {why}");
            Err(vm.error(ErrKind::Syntax, &what))
        };
        let once = |c: char| flags.matches(c).count() == 1;
        if !flags.chars().all(|c| "dgimsuvy".contains(c) && once(c)) {
            return bad(self, "Invalid flags");
        }
        let unicode = flags.contains(['u', 'v']);
        let key = (source.to_owned(), flags.to_owned());
        let (program, names) = match self.regexes.get(&key) {
            Some(made) => made.clone(),
            None => {
                let made = match compile(&key) {
                    Ok(made) => made,
                    Err(e) => return bad(self, &e.to_string()),
                };
                self.regexes.insert(key, Made::clone(&made));
                made
            }
        };
        let source = if source.is_empty() { "(?:)".into() } else { source.to_owned() };
        let mut flags: Vec<char> = flags.chars().collect();
        flags.sort_unstable();
        let r = Regex { source, flags: flags.into_iter().collect(), program, names, unicode };
        let r = self.heap.new_obj(self.intr.regex, Kind::Regex(Box::new(r)));
        let i = r.as_obj().expect("object");
        self.heap.add_with(i, A_LAST_INDEX, Value::num(0.0), WRITE);
        Ok(r)
    }

    /// A text as bytes, if it is plain ASCII: those are searched several
    /// times faster. The last one is kept, for loops around `exec`.
    fn ascii(&mut self, text: &Units) -> Option<Rc<str>> {
        if let Some((t, bytes)) = &self.last_text
            && t.is(text)
        {
            return bytes.clone();
        }
        let plain = text.iter().all(|&c| c < 128);
        let bytes = plain.then(|| text.iter().map(|&c| c as u8 as char).collect::<String>().into());
        self.last_text = Some((text.clone(), bytes));
        self.last_text.as_ref()?.1.clone()
    }

    pub(crate) fn regex_of(&mut self, v: Value) -> Result<&Regex, Throw> {
        let ok = v.as_obj().is_some_and(|i| matches!(self.heap.obj(i).kind, Kind::Regex(_)));
        if !ok {
            return Err(self.error(ErrKind::Type, "this needs a regular expression"));
        }
        match &self.heap.obj(v.as_obj().expect("object")).kind {
            Kind::Regex(r) => Ok(r),
            _ => unreachable!("checked"),
        }
    }

    /// Keeps the last match, for `RegExp.$1` and its like.
    fn matched(&mut self, text: &Units, groups: impl Iterator<Item = Option<(usize, usize)>>) {
        self.matched.clear();
        self.matched.extend(groups);
        self.matched_in = Some(text.clone());
    }

    /// The first match in `text` from place `from`: each group's start and
    /// end. With `sticky`, only one right there.
    fn find_match(&mut self, r: Value, text: &Units, from: usize) -> Result<Option<Groups>, Throw> {
        let r = self.regex_of(r)?;
        let (program, unicode) = (r.program.clone(), r.unicode);
        let sticky = r.flags.contains('y');
        if from > text.len() {
            return Ok(None);
        }
        let program = match program {
            Program::Regress(r) => r,
            Program::Spark(s) => {
                let there = s.find(text, from, sticky, &mut self.desk);
                let found = there.then(|| s.found(&self.desk).collect::<Groups>());
                let end = found.as_ref().and_then(|m| m[0]).map_or(text.len(), |m| m.1);
                self.spend(end - from.min(end))?;
                return Ok(found);
            }
        };
        let found = match (self.ascii(text), unicode) {
            (Some(bytes), _) => program.find_from_ascii(&bytes, from).next(),
            (_, true) => program.find_from_utf16(text, from).next(),
            (_, false) => program.find_from_ucs2(text, from).next(),
        };
        let found = found.filter(|m| !sticky || m.start() == from);
        self.spend(found.as_ref().map_or(text.len() - from, |m| m.end().max(from) - from))?;
        Ok(found.map(|m| m.groups().map(|g| g.map(|r| (r.start, r.end))).collect()))
    }
}

/// `regex.exec(text)`
pub(crate) fn exec(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let given = vm.to_string_value(arg(a, 0))?;
    let text = vm.heap.flat(given.as_str().expect("string"));
    let r = vm.regex_of(this)?;
    let (names, indices) = (r.names.clone(), r.flags.contains('d'));
    let moves = r.flags.contains(['g', 'y']);
    let from = match moves {
        true => {
            let n = vm.get_named(this, A_LAST_INDEX)?;
            vm.to_number(n)?.max(0.0) as usize
        }
        false => 0,
    };
    let Some(m) = vm.find_match(this, &text, from)? else {
        if moves {
            vm.set_named(this, A_LAST_INDEX, Value::num(0.0))?;
        }
        return Ok(Value::NULL);
    };
    vm.matched(&text, m.iter().copied());
    let (start, end) = m[0].expect("the whole match");
    if moves {
        vm.set_named(this, A_LAST_INDEX, Value::num(end as f64))?;
    }
    let piece = |vm: &mut Engine, g: &Option<(usize, usize)>| match g {
        Some((s, e)) => vm.heap.piece(&text, *s, *e),
        None => Value::UNDEFINED,
    };
    let list: Vec<Value> = m.iter().map(|g| piece(vm, g)).collect();
    let groups = match names.is_empty() {
        true => Value::UNDEFINED,
        false => {
            let o = vm.heap.new_obj(Value::NULL, Kind::Plain);
            for (name, n) in names.iter() {
                let k = vm.heap.atom(name);
                let v = list.get(*n).copied().unwrap_or(Value::UNDEFINED);
                // Two branches may use one name: the one that matched counts.
                if vm.heap.find(vm.heap.obj(o.as_obj().expect("object")), k).is_none()
                    || v != Value::UNDEFINED
                {
                    vm.define(o.as_obj().expect("object"), k, v, PLAIN)?;
                }
            }
            o
        }
    };
    let out = vm.new_array(list);
    let i = out.as_obj().expect("array");
    vm.heap.add_prop(i, A_INDEX, Value::num(start as f64));
    let (input, g) = (vm.heap.atom("input"), vm.heap.atom("groups"));
    vm.heap.add_prop(i, input, given);
    vm.heap.add_prop(i, g, groups);
    if indices {
        let pair = |vm: &mut Engine, g: &Option<(usize, usize)>| match g {
            Some((s, e)) => vm.new_array(vec![Value::num(*s as f64), Value::num(*e as f64)]),
            None => Value::UNDEFINED,
        };
        let list = m.iter().map(|g| pair(vm, g)).collect();
        let list = vm.new_array(list);
        let k = vm.heap.atom("indices");
        vm.heap.add_prop(i, k, list);
    }
    Ok(out)
}

/// For the library: whether the usual `exec` finds anything, from
/// `lastIndex` on where that counts.
pub(crate) fn test(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let text = flat_string(vm, arg(a, 0))?;
    let moves = vm.regex_of(this)?.flags.contains(['g', 'y']);
    let mut from = 0;
    if moves {
        let n = vm.get_named(this, A_LAST_INDEX)?;
        from = vm.to_number(n)?.max(0.0) as usize;
    }
    let m = vm.find_match(this, &text, from)?;
    if let Some(m) = &m {
        vm.matched(&text, m.iter().copied());
    }
    if moves {
        let end = m.as_ref().map_or(0, |m| m[0].expect("the whole match").1);
        vm.set_named(this, A_LAST_INDEX, Value::num(end as f64))?;
    }
    Ok(Value::bool(m.is_some()))
}

/// For the library: how many numbers `all` gives for each match.
pub(crate) fn width(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let n = groups(&vm.regex_of(arg(a, 0))?.source).0;
    Ok(Value::num((n * 2 + 2) as f64))
}

/// For the library: every match in a text, as one flat list of numbers:
/// for each match the start and end of every group, -1 for none.
pub(crate) fn all(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let text = flat_string(vm, arg(a, 1))?;
    let out = every(vm, &text, a)?;
    let wide = width(vm, this, a)?.as_num() as usize;
    if out.len() >= wide {
        let place = |v: &Value| (v.as_num() >= 0.0).then(|| v.as_num() as usize);
        let last = out[out.len() - wide..].chunks(2);
        vm.matched(&text, last.map(|g| Some((place(&g[0])?, place(&g[1])?))));
    }
    Ok(vm.new_array(out))
}

/// For the library: the text of the last match anywhere, and where each of
/// its groups starts and ends, as [`all`] says it.
pub(crate) fn last(vm: &mut Engine, _: Value, _: &[Value]) -> Got {
    let text = match vm.matched_in.clone() {
        Some(text) => vm.heap.piece(&text, 0, text.len()),
        None => vm.heap.string(&[]),
    };
    let mut out = vec![text];
    for g in &vm.matched {
        out.extend(g.map_or([-1.0; 2], |g| [g.0 as f64, g.1 as f64]).map(Value::num));
    }
    Ok(vm.new_array(out))
}

fn every(vm: &mut Engine, text: &Units, a: &[Value]) -> Result<Vec<Value>, Throw> {
    let mut from = vm.to_number(arg(a, 2))? as usize;
    let most = vm.to_number(arg(a, 3))?;
    let mut out = Vec::new();
    let mut n = 0.0;
    let ends = |g: Option<std::ops::Range<usize>>| {
        g.map_or([-1.0; 2], |g| [g.start as f64, g.end as f64]).map(Value::num)
    };
    let r = vm.regex_of(arg(a, 0))?;
    if !r.flags.contains('y') && from <= text.len() {
        let (program, unicode) = (r.program.clone(), r.unicode);
        let program = match program {
            Program::Regress(r) => r,
            Program::Spark(s) => {
                while n < most && s.find(text, from, false, &mut vm.desk) {
                    out.extend(s.found(&vm.desk).flat_map(|g| ends(g.map(|g| g.0..g.1))));
                    let (start, end) = s.found(&vm.desk).next().flatten().expect("the match");
                    // After an empty match the next is looked for one letter on.
                    from = if start == end { end + 1 } else { end };
                    n += 1.0;
                    if from > text.len() {
                        break;
                    }
                }
                vm.spend(text.len() + out.len())?;
                return Ok(out);
            }
        };
        let mut put = |m: regress::Match| {
            out.extend(m.groups().flat_map(ends));
            n += 1.0;
            n < most
        };
        match (vm.ascii(text), unicode) {
            (Some(bytes), _) => program.find_from_ascii(&bytes, from).all(&mut put),
            (_, true) => program.find_from_utf16(text, from).all(&mut put),
            (_, false) => program.find_from_ucs2(text, from).all(&mut put),
        };
        vm.spend(text.len() + out.len())?;
        return Ok(out);
    }
    while n < most
        && let Some(m) = vm.find_match(arg(a, 0), text, from)?
    {
        let (start, end) = m[0].expect("the whole match");
        out.extend(m.iter().flat_map(|g| ends(g.map(|g| g.0..g.1))));
        // After an empty match the next is looked for one letter on.
        from = if start == end { end + 1 } else { end };
        n += 1.0;
    }
    Ok(out)
}
