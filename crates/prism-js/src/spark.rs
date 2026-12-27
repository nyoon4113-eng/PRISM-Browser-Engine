// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Spark: regular expressions, matched fast. A pattern becomes a short
//! program that tries things in the order JavaScript says and goes back to
//! the last choice when something does not fit. Most of the speed comes from
//! what need not be tried: places where a match cannot start, and choices
//! that cannot come out differently.
//!
//! Patterns with parts that are rare on the web (look-behind, the flags `u`
//! and `v`, letters outside ASCII without regard to case) are not for
//! Spark: [`Spark::new`] gives `None`, and the `regress` crate does them.

use std::ops::Range;

/// Characters: which of the first 256, and ranges of the others.
#[derive(Clone, Debug, Default, PartialEq)]
struct Set {
    low: [u64; 4],
    high: Vec<(u16, u16)>,
}

impl Set {
    fn add(&mut self, from: u16, to: u16) {
        for c in from..=to.min(255) {
            self.low[usize::from(c >> 6)] |= 1 << (c & 63);
            if c == 255 {
                break;
            }
        }
        if to > 255 {
            self.high.push((from.max(256), to));
        }
    }

    fn join(&mut self, other: &Set) {
        for (a, b) in self.low.iter_mut().zip(other.low) {
            *a |= b;
        }
        self.high.extend(&other.high);
    }

    /// Puts the ranges in order, with none touching another.
    fn tidy(&mut self) {
        self.high.sort_unstable();
        let mut out: Vec<(u16, u16)> = Vec::new();
        for &(a, b) in &self.high {
            match out.last_mut() {
                Some(l) if u32::from(a) <= u32::from(l.1) + 1 => l.1 = l.1.max(b),
                _ => out.push((a, b)),
            }
        }
        self.high = out;
    }

    fn turned(&self) -> Set {
        let mut from = self.clone();
        from.tidy();
        let mut out = Set { low: from.low.map(|b| !b), high: Vec::new() };
        let mut at = 256u32;
        for &(a, b) in &from.high {
            if at < u32::from(a) {
                out.high.push((at as u16, a - 1));
            }
            at = u32::from(b) + 1;
        }
        if at <= 0xffff {
            out.high.push((at as u16, 0xffff));
        }
        out
    }

    #[inline(always)]
    fn has(&self, c: u16) -> bool {
        match c {
            0..=255 => self.low[usize::from(c >> 6)] >> (c & 63) & 1 != 0,
            _ => self.has_high(c),
        }
    }

    fn has_high(&self, c: u16) -> bool {
        let k = self.high.partition_point(|r| r.1 < c);
        self.high.get(k).is_some_and(|r| r.0 <= c)
    }

    fn meets(&self, other: &Set) -> bool {
        self.low.iter().zip(other.low).any(|(a, b)| a & b != 0)
            || self.high.iter().any(|a| other.high.iter().any(|b| a.0 <= b.1 && b.0 <= a.1))
    }

    fn of(ranges: &[(u16, u16)]) -> Set {
        let mut s = Set::default();
        ranges.iter().for_each(|&(a, b)| s.add(a, b));
        s
    }

    fn all() -> Set {
        Set::of(&[(0, 0xffff)])
    }

    /// The only character in it, if there is one.
    fn single(&self) -> Option<u16> {
        let n: u32 = self.low.iter().map(|b| b.count_ones()).sum();
        match (n, &self.high[..]) {
            (1, []) => (0..256).find(|&c| self.has(c)),
            (0, &[(a, b)]) if a == b => Some(a),
            _ => None,
        }
    }
}

fn digits() -> Set {
    Set::of(&[(48, 57)])
}

fn words() -> Set {
    Set::of(&[(48, 57), (65, 90), (95, 95), (97, 122)])
}

fn spaces() -> Set {
    Set::of(&[
        (9, 13),
        (32, 32),
        (0xa0, 0xa0),
        (0x1680, 0x1680),
        (0x2000, 0x200a),
        (0x2028, 0x2029),
        (0x202f, 0x202f),
        (0x205f, 0x205f),
        (0x3000, 0x3000),
        (0xfeff, 0xfeff),
    ])
}

fn ends_line(c: u16) -> bool {
    matches!(c, 10 | 13 | 0x2028 | 0x2029)
}

fn is_word(c: u16) -> bool {
    c < 128 && (c as u8).is_ascii_alphanumeric() || c == 95
}

/// A pattern, read.
#[derive(Clone, Debug)]
enum Node {
    Set(Set),
    Start,
    End,
    LineStart,
    LineEnd,
    /// Where a word starts or ends, or where not.
    Edge(bool),
    Group(usize, Box<Node>),
    Row(Vec<Node>),
    Any(Vec<Node>),
    Back(usize),
    Ahead(bool, Box<Node>),
    Again {
        node: Box<Node>,
        min: u32,
        max: u32,
        greedy: bool,
        /// The groups inside.
        groups: Range<usize>,
    },
}

struct Reader<'a> {
    text: &'a [u16],
    at: usize,
    groups: usize,
    /// How many there are in all.
    all: usize,
    any_case: bool,
    lines: bool,
    dot_all: bool,
    depth: usize,
}

type Read<T = Node> = Option<T>;

impl Reader<'_> {
    fn next(&self) -> Option<char> {
        self.text.get(self.at).map(|&c| char::from_u32(c.into()).unwrap_or('\u{fffd}'))
    }

    fn take(&mut self, c: char) -> bool {
        let there = self.next() == Some(c);
        self.at += usize::from(there);
        there
    }

    fn any(&mut self) -> Read {
        self.depth += 1;
        if self.depth > 100 {
            return None;
        }
        let mut all = vec![self.row()?];
        while self.take('|') {
            all.push(self.row()?);
        }
        self.depth -= 1;
        Some(if all.len() == 1 { all.pop()? } else { Node::Any(all) })
    }

    fn row(&mut self) -> Read {
        let mut row = Vec::new();
        while !matches!(self.next(), None | Some('|' | ')')) {
            let first = self.groups;
            // `{2}` with nothing before it to repeat.
            if self.next() == Some('{') && self.times()?.is_some() {
                return None;
            }
            let node = self.one()?;
            let Some((min, max)) = self.times()? else {
                row.push(node);
                continue;
            };
            if !matches!(
                node,
                Node::Set(_)
                    | Node::Group(..)
                    | Node::Row(_)
                    | Node::Any(_)
                    | Node::Back(_)
                    | Node::Again { .. }
            ) {
                return None;
            }
            let greedy = !self.take('?');
            let groups = first..self.groups;
            row.push(Node::Again { node: Box::new(node), min, max, greedy, groups });
        }
        Some(if row.len() == 1 { row.pop()? } else { Node::Row(row) })
    }

    /// `*`, `+`, `?` or `{..}`, if one comes.
    fn times(&mut self) -> Read<Option<(u32, u32)>> {
        let most = u32::MAX;
        let simple = match self.next() {
            Some('*') => (0, most),
            Some('+') => (1, most),
            Some('?') => (0, 1),
            Some('{') => {
                let was = self.at;
                self.at += 1;
                let Some(min) = self.number() else {
                    // Then it is a bracket like any letter.
                    self.at = was;
                    return if self.text.get(was + 1) == Some(&44) { None } else { Some(None) };
                };
                let max = if self.take(',') { self.number().unwrap_or(most) } else { min };
                if !self.take('}') || max < min {
                    return None;
                }
                return Some(Some((min, max)));
            }
            _ => return Some(None),
        };
        self.at += 1;
        Some(Some(simple))
    }

    fn number(&mut self) -> Option<u32> {
        let (from, mut n) = (self.at, 0u32);
        while let Some(d) = self.next().and_then(|c| c.to_digit(10)) {
            n = n.checked_mul(10)?.checked_add(d)?;
            self.at += 1;
        }
        (self.at > from).then_some(n)
    }

    /// The set of one character, without regard to case if so wished.
    fn letter(&self, c: u16) -> Read {
        self.cased(Set::of(&[(c, c)])).map(Node::Set)
    }

    fn cased(&self, mut s: Set) -> Read<Set> {
        if self.any_case {
            // Outside ASCII letters have cases of their own.
            if s.low[2] | s.low[3] != 0 || !s.high.is_empty() {
                return None;
            }
            let big = s.low[1] & 0x07ff_fffe;
            let small = s.low[1] >> 32 & 0x07ff_fffe;
            s.low[1] |= big << 32 | small;
        }
        s.tidy();
        Some(s)
    }

    fn one(&mut self) -> Read {
        let c = self.next()?;
        self.at += 1;
        Some(match c {
            '^' if self.lines => Node::LineStart,
            '$' if self.lines => Node::LineEnd,
            '^' => Node::Start,
            '$' => Node::End,
            '.' if self.dot_all => Node::Set(Set::all()),
            '.' => Node::Set(Set::of(&[(10, 10), (13, 13), (0x2028, 0x2029)]).turned()),
            '(' => self.group()?,
            '[' => Node::Set(self.class()?),
            '\\' => self.escape()?,
            '*' | '+' | '?' => return None,
            _ => self.letter(self.text[self.at - 1])?,
        })
    }

    fn group(&mut self) -> Read {
        let mut group = None;
        let mut ahead = None;
        if self.take('?') {
            match self.next()? {
                ':' => self.at += 1,
                '=' | '!' => {
                    ahead = Some(self.next()? == '!');
                    self.at += 1;
                }
                '<' if !matches!(self.text.get(self.at + 1), Some(&(61 | 33))) => {
                    while self.next()? != '>' {
                        self.at += 1;
                    }
                    self.at += 1;
                    group = Some(());
                }
                _ => return None,
            }
        } else {
            group = Some(());
        }
        let group = group.map(|()| {
            self.groups += 1;
            self.groups
        });
        let node = Box::new(self.any()?);
        if !self.take(')') {
            return None;
        }
        Some(match (group, ahead) {
            (Some(g), _) => Node::Group(g, node),
            (_, Some(not)) => Node::Ahead(not, node),
            _ => Node::Row(vec![*node]),
        })
    }

    /// A class escape like `\d`, by its letter.
    fn class_escape(c: char) -> Option<Set> {
        let s = match c.to_ascii_lowercase() {
            'd' => digits(),
            'w' => words(),
            's' => spaces(),
            _ => return None,
        };
        Some(if c.is_ascii_uppercase() { s.turned() } else { s })
    }

    /// An escape that stands for one character, after its backslash.
    fn char_escape(&mut self) -> Option<u16> {
        let c = self.next()?;
        self.at += 1;
        let hex = |me: &mut Self, n: usize| {
            let digits = me.text.get(me.at..me.at + n)?;
            let digits = String::from_utf16(digits).ok()?;
            me.at += n;
            digits.chars().all(|c| c.is_ascii_hexdigit()).then_some(())?;
            u16::from_str_radix(&digits, 16).ok()
        };
        Some(match c {
            't' => 9,
            'n' => 10,
            'v' => 11,
            'f' => 12,
            'r' => 13,
            '0' if !self.next().is_some_and(|c| c.is_ascii_digit()) => 0,
            'x' => hex(self, 2)?,
            'u' => hex(self, 4)?,
            c if c.is_ascii_alphanumeric() => return None,
            _ => self.text[self.at - 1],
        })
    }

    fn escape(&mut self) -> Read {
        let c = self.next()?;
        if let Some(s) = Self::class_escape(c) {
            self.at += 1;
            return Some(Node::Set(s));
        }
        match c {
            'b' | 'B' => {
                self.at += 1;
                Some(Node::Edge(c == 'b'))
            }
            '1'..='9' => {
                let n = self.number()? as usize;
                (n <= self.all && !self.any_case).then_some(Node::Back(n))
            }
            _ => {
                let c = self.char_escape()?;
                self.letter(c)
            }
        }
    }

    fn class(&mut self) -> Read<Set> {
        let not = self.take('^');
        let mut all = Set::default();
        // What does not mind case, as it holds both.
        let mut whole = Set::default();
        loop {
            let c = self.next()?;
            if c == ']' {
                self.at += 1;
                break;
            }
            let Some(from) = self.class_one(&mut whole)? else { continue };
            let range =
                self.next() == Some('-') && self.text.get(self.at + 1).is_some_and(|&c| c != 93);
            if !range {
                all.add(from, from);
                continue;
            }
            self.at += 1;
            match self.class_one(&mut whole)? {
                Some(to) if from <= to => all.add(from, to),
                Some(_) => return None,
                // `[a-\d]`: the dash is one too.
                None => [from, 45].into_iter().for_each(|c| all.add(c, c)),
            }
        }
        let mut all = self.cased(all)?;
        all.join(&whole);
        all.tidy();
        Some(if not { all.turned() } else { all })
    }

    /// One character of a class. A set like `\d` goes to `whole`.
    fn class_one(&mut self, whole: &mut Set) -> Read<Option<u16>> {
        let c = self.next()?;
        self.at += 1;
        if c != '\\' {
            return Some(Some(self.text[self.at - 1]));
        }
        let c = self.next()?;
        if let Some(s) = Self::class_escape(c) {
            self.at += 1;
            whole.join(&s);
            return Some(None);
        }
        if c == 'b' {
            self.at += 1;
            return Some(Some(8));
        }
        self.char_escape().map(Some)
    }
}

/// One step of the program. `usize`s are steps to go on at.
#[derive(Debug)]
enum Step {
    Char(u16),
    Set(usize),
    /// Characters of a set, as many as there are up to `max`, and then at
    /// least `min`. Without `back` no fewer are tried after.
    Run {
        set: usize,
        min: u32,
        max: u32,
        greedy: bool,
        back: bool,
    },
    Start,
    End,
    LineStart,
    LineEnd,
    Edge(bool),
    /// Tries the first, and if that does not lead to a match the second.
    Either(usize, usize),
    /// The same for two that start with different characters: the second at
    /// once if the next one is not of the set.
    Choose(usize, usize, usize),
    Go(usize),
    /// Note the place.
    Save(usize),
    Back(usize),
    /// A look ahead, that ends with `Done`, and where it goes on.
    Ahead(bool, usize),
    /// Counts from 0.
    Count(usize),
    /// The top of a loop: the place of its count, how often, and its end.
    Again {
        count: usize,
        min: u32,
        max: u32,
        greedy: bool,
        end: usize,
        groups: Range<usize>,
    },
    /// The end of a turn: back to the top, unless the turn took nothing.
    Turn {
        count: usize,
        min: u32,
        top: usize,
    },
    Done,
}

/// A pattern as a program.
#[derive(Debug)]
pub(crate) struct Spark {
    steps: Vec<Step>,
    sets: Vec<Set>,
    /// How many groups there are, the whole match among them.
    groups: usize,
    counts: usize,
    /// What a match may start with; `None` if it may be empty.
    first: Option<Set>,
    /// The match starts at the start of the text or nowhere.
    fixed: bool,
}

/// What to go back to, or to undo on the way.
enum Mark {
    /// The bottom of a look ahead.
    Floor,
    Place {
        step: usize,
        at: usize,
    },
    /// A run that may take fewer (or for a lazy one more) characters.
    Run {
        step: usize,
        least: usize,
        at: usize,
    },
    Saved(usize, usize),
}

/// What a match needs while it is looked for. Kept from one to the next.
#[derive(Default)]
pub(crate) struct Desk {
    marks: Vec<Mark>,
    /// Where groups start and end, then the counts and places of loops.
    notes: Vec<usize>,
}

const NOWHERE: usize = usize::MAX;
/// Longer programs are not worth it.
const LONGEST: usize = 20_000;

impl Spark {
    pub fn new(source: &str, flags: &str) -> Option<Spark> {
        if flags.contains(['u', 'v']) {
            return None;
        }
        let text: Vec<u16> = source.encode_utf16().collect();
        let mut reader = Reader {
            text: &text,
            at: 0,
            groups: 0,
            all: 0,
            any_case: flags.contains('i'),
            lines: flags.contains('m'),
            dot_all: flags.contains('s'),
            depth: 0,
        };
        // Twice: a number may refer to a group that comes later.
        reader.all = usize::MAX;
        reader.any()?;
        let all = reader.groups;
        (reader.at, reader.groups, reader.depth, reader.all) = (0, 0, 0, all);
        let node = reader.any()?;
        if reader.at != text.len() {
            return None;
        }
        // Names of groups may be used for them: not here.
        if source.contains("\\k") {
            return None;
        }
        let mut made = Spark {
            steps: Vec::new(),
            sets: Vec::new(),
            groups: all + 1,
            counts: 0,
            first: None,
            fixed: false,
        };
        let mut first = Set::default();
        if !starts(&node, &mut first) {
            first.tidy();
            made.first = Some(first);
        }
        made.fixed = is_fixed(&node);
        made.write(&node, None)?;
        made.steps.push(Step::Done);
        Some(made)
    }

    fn set(&mut self, s: &Set) -> usize {
        let k = self.sets.iter().position(|x| x == s);
        k.unwrap_or_else(|| {
            self.sets.push(s.clone());
            self.sets.len() - 1
        })
    }

    /// Writes the steps of `node`. `next` is what may come after it, if it is
    /// known and something must.
    fn write(&mut self, node: &Node, next: Option<&Set>) -> Option<()> {
        if self.steps.len() > LONGEST {
            return None;
        }
        match node {
            Node::Set(s) => {
                let step = match s.single() {
                    Some(c) => Step::Char(c),
                    None => Step::Set(self.set(s)),
                };
                self.steps.push(step);
            }
            Node::Start => self.steps.push(Step::Start),
            Node::End => self.steps.push(Step::End),
            Node::LineStart => self.steps.push(Step::LineStart),
            Node::LineEnd => self.steps.push(Step::LineEnd),
            Node::Edge(b) => self.steps.push(Step::Edge(*b)),
            Node::Back(n) => self.steps.push(Step::Back(*n)),
            Node::Group(n, node) => {
                self.steps.push(Step::Save(n * 2));
                self.write(node, next)?;
                self.steps.push(Step::Save(n * 2 + 1));
            }
            Node::Row(row) => {
                for (k, node) in row.iter().enumerate() {
                    // What the rest starts with, as far as it cannot be empty.
                    let mut after = Set::default();
                    let mut open = true;
                    for n in &row[k + 1..] {
                        open = starts(n, &mut after);
                        if !open {
                            break;
                        }
                    }
                    if open && let Some(next) = next {
                        after.join(next);
                        open = false;
                    }
                    self.write(node, (!open).then_some(&after))?;
                }
            }
            Node::Any(all) => {
                let mut ends = Vec::new();
                for (k, node) in all.iter().enumerate() {
                    if k + 1 == all.len() {
                        self.write(node, next)?;
                        break;
                    }
                    let at = self.steps.len();
                    self.steps.push(Step::Done);
                    self.write(node, next)?;
                    ends.push(self.steps.len());
                    self.steps.push(Step::Done);
                    let (one, other) = (at + 1, self.steps.len());
                    self.steps[at] = self.choice(node, one, other);
                }
                let end = self.steps.len();
                ends.into_iter().for_each(|k| self.steps[k] = Step::Go(end));
            }
            Node::Ahead(not, node) => {
                let at = self.steps.len();
                self.steps.push(Step::Done);
                self.write(node, None)?;
                self.steps.push(Step::Done);
                self.steps[at] = Step::Ahead(*not, self.steps.len());
            }
            Node::Again { node, min, max, greedy, groups } => {
                self.write_again(node, *min, *max, *greedy, groups, next)?
            }
        }
        Some(())
    }

    /// The step for a choice between `node`, which starts at `one`, and
    /// what is at `other`.
    fn choice(&mut self, node: &Node, one: usize, other: usize) -> Step {
        let mut first = Set::default();
        if starts(node, &mut first) {
            return Step::Either(one, other);
        }
        first.tidy();
        Step::Choose(self.set(&first), one, other)
    }

    fn write_again(
        &mut self,
        node: &Node,
        min: u32,
        max: u32,
        greedy: bool,
        groups: &Range<usize>,
        next: Option<&Set>,
    ) -> Option<()> {
        let bare = match node {
            Node::Row(row) if row.len() == 1 => &row[0],
            node => node,
        };
        if let Node::Set(s) = bare {
            let back = next.is_none_or(|n| n.meets(s)) && min != max;
            let set = self.set(s);
            // What must stop it stops a lazy one at the same place.
            self.steps.push(Step::Run { set, min, max, greedy: greedy || !back, back });
            return Some(());
        }
        if max == 0 {
            return Some(());
        }
        let mut inside = Set::default();
        let empty = starts(node, &mut inside);
        if (min, max) == (0, 1) && !empty && groups.is_empty() {
            let at = self.steps.len();
            self.steps.push(Step::Done);
            self.write(node, next)?;
            let end = self.steps.len();
            self.steps[at] = match greedy {
                true => self.choice(node, at + 1, end),
                false => Step::Either(end, at + 1),
            };
            return Some(());
        }
        // After a turn comes another, or what follows.
        let after = next.filter(|_| !empty).map(|n| {
            inside.join(n);
            inside
        });
        let count = self.counts;
        self.counts += 2;
        self.steps.push(Step::Count(count));
        let top = self.steps.len();
        self.steps.push(Step::Done);
        self.write(node, after.as_ref())?;
        self.steps.push(Step::Turn { count, min, top });
        let end = self.steps.len();
        self.steps[top] = Step::Again { count, min, max, greedy, end, groups: groups.clone() };
        Some(())
    }

    /// Looks for a match in `text` from place `from` on, or with `there`
    /// only right there. The start and end of each group are in the desk's
    /// notes then: `usize::MAX` for one that took no part.
    pub fn find(&self, text: &[u16], from: usize, there: bool, desk: &mut Desk) -> bool {
        let mut at = from;
        let there = there || self.fixed;
        if self.fixed && from > 0 {
            return false;
        }
        loop {
            if let Some(first) = &self.first {
                let rest = &text[at.min(text.len())..];
                match (there, first.single()) {
                    (true, _) if !rest.first().is_some_and(|&c| first.has(c)) => return false,
                    (true, _) => {}
                    (_, Some(c)) => match rest.iter().position(|&x| x == c) {
                        Some(k) => at += k,
                        None => return false,
                    },
                    _ => match rest.iter().position(|&x| first.has(x)) {
                        Some(k) => at += k,
                        None => return false,
                    },
                }
            }
            if self.at(text, at, desk) {
                return true;
            }
            at += 1;
            if there || at > text.len() {
                return false;
            }
        }
    }

    /// The groups of the match that was found.
    pub fn found<'a>(&self, desk: &'a Desk) -> impl Iterator<Item = Option<(usize, usize)>> + 'a {
        let notes = &desk.notes[..self.groups * 2];
        notes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[a, b]| (b != NOWHERE && a != NOWHERE).then_some((a, b)))
    }

    /// Whether there is a match right at `start`.
    fn at(&self, text: &[u16], start: usize, desk: &mut Desk) -> bool {
        let Desk { marks, notes } = desk;
        marks.clear();
        notes.clear();
        notes.resize(self.groups * 2 + self.counts, NOWHERE);
        let counts = self.groups * 2;
        let (mut at, mut step) = (start, 0);
        let note = |marks: &mut Vec<Mark>, notes: &mut Vec<usize>, k: usize, v: usize| {
            marks.push(Mark::Saved(k, notes[k]));
            notes[k] = v;
        };
        loop {
            // Whether this step fits, and then the next one.
            let fits = match &self.steps[step] {
                Step::Char(c) => {
                    let fits = text.get(at) == Some(c);
                    at += 1;
                    fits
                }
                Step::Set(s) => {
                    let fits = text.get(at).is_some_and(|&c| self.sets[*s].has(c));
                    at += 1;
                    fits
                }
                &Step::Run { set, min, max, greedy, back } => {
                    let set = &self.sets[set];
                    let rest = &text[at..];
                    let most = if greedy { max } else { min };
                    let most = rest.len().min(most as usize);
                    let n = rest[..most].iter().position(|&c| !set.has(c)).unwrap_or(most);
                    let fits = n >= min as usize;
                    if fits && back && (n > min as usize || !greedy) {
                        // For a lazy one: the most it may come to take.
                        let least = match greedy {
                            true => at + min as usize,
                            false => at.saturating_add(max as usize),
                        };
                        marks.push(Mark::Run { step, least, at: at + n });
                    }
                    at += n;
                    fits
                }
                Step::Start => at == 0,
                Step::End => at == text.len(),
                Step::LineStart => at == 0 || ends_line(text[at - 1]),
                Step::LineEnd => text.get(at).is_none_or(|&c| ends_line(c)),
                Step::Edge(yes) => {
                    let before = at > 0 && is_word(text[at - 1]);
                    let after = text.get(at).is_some_and(|&c| is_word(c));
                    (before != after) == *yes
                }
                &Step::Either(one, other) => {
                    marks.push(Mark::Place { step: other, at });
                    step = one;
                    continue;
                }
                &Step::Choose(set, one, other) => {
                    if text.get(at).is_some_and(|&c| self.sets[set].has(c)) {
                        marks.push(Mark::Place { step: other, at });
                        step = one;
                    } else {
                        step = other;
                    }
                    continue;
                }
                &Step::Go(to) => {
                    step = to;
                    continue;
                }
                &Step::Save(k) => {
                    note(marks, notes, k, at);
                    true
                }
                &Step::Back(n) => {
                    let (a, b) = (notes[n * 2], notes[n * 2 + 1]);
                    if a == NOWHERE || b == NOWHERE {
                        true
                    } else {
                        let same = text.get(at..at + (b - a)) == Some(&text[a..b]);
                        at += b - a;
                        same
                    }
                }
                &Step::Ahead(..) => {
                    marks.push(Mark::Place { step: usize::MAX - step, at });
                    marks.push(Mark::Floor);
                    true
                }
                &Step::Count(k) => {
                    note(marks, notes, counts + k, 0);
                    true
                }
                Step::Again { count, min, max, greedy, end, groups } => {
                    let k = counts + count;
                    let done = notes[k];
                    if done >= *max as usize {
                        step = *end;
                        continue;
                    }
                    if done >= *min as usize {
                        if !greedy {
                            // The turn is tried after what follows.
                            marks.push(Mark::Run { step, least: done, at });
                            step = *end;
                            continue;
                        }
                        marks.push(Mark::Place { step: *end, at });
                    }
                    self.turn(marks, notes, k, at, groups);
                    true
                }
                &Step::Turn { count, min, top } => {
                    let k = counts + count;
                    if notes[k + 1] == at && notes[k] > min as usize {
                        false
                    } else {
                        step = top;
                        continue;
                    }
                }
                Step::Done => {
                    let floor = marks.iter().rposition(|m| matches!(m, Mark::Floor));
                    let Some(floor) = floor else {
                        (notes[0], notes[1]) = (start, at);
                        return true;
                    };
                    let Mark::Place { step: from, at: was } = marks[floor - 1] else {
                        unreachable!("a look ahead starts with its place")
                    };
                    let from = usize::MAX - from;
                    let Step::Ahead(not, end) = self.steps[from] else {
                        unreachable!("a look ahead")
                    };
                    if not {
                        // What it noted is not for others.
                        for m in marks.drain(floor - 1..).rev() {
                            if let Mark::Saved(k, v) = m {
                                notes[k] = v;
                            }
                        }
                        false
                    } else {
                        // Its choices are made; what it noted can be undone.
                        let mut kept = floor - 1;
                        for k in floor + 1..marks.len() {
                            if let Mark::Saved(..) = marks[k] {
                                marks.swap(kept, k);
                                kept += 1;
                            }
                        }
                        marks.truncate(kept);
                        at = was;
                        step = end;
                        continue;
                    }
                }
            };
            if fits {
                step += 1;
                continue;
            }
            // Back to the last choice.
            loop {
                match marks.pop() {
                    None => return false,
                    Some(Mark::Floor) => {
                        let Some(Mark::Place { step: from, at: was }) = marks.pop() else {
                            unreachable!("a look ahead starts with its place")
                        };
                        let Step::Ahead(not, end) = self.steps[usize::MAX - from] else {
                            unreachable!("a look ahead")
                        };
                        // Nothing there: just what one that must not match wants.
                        if not {
                            (step, at) = (end, was);
                            break;
                        }
                    }
                    Some(Mark::Place { step: s, at: a }) => {
                        (step, at) = (s, a);
                        break;
                    }
                    Some(Mark::Saved(k, v)) => notes[k] = v,
                    Some(Mark::Run { step: s, least, at: a }) => match &self.steps[s] {
                        Step::Run { greedy: true, .. } => {
                            let mut a = a - 1;
                            // Where what follows cannot start, it need not be tried.
                            if let Some(Step::Char(c)) = self.steps.get(s + 1) {
                                while a > least && text.get(a) != Some(c) {
                                    a -= 1;
                                }
                            }
                            if a > least {
                                marks.push(Mark::Run { step: s, least, at: a });
                            }
                            (step, at) = (s + 1, a);
                            break;
                        }
                        Step::Run { set, .. } => {
                            // One more, if there may be.
                            let set = &self.sets[*set];
                            let more =
                                |a: usize| a < least && text.get(a).is_some_and(|&c| set.has(c));
                            if more(a) {
                                let mut a = a + 1;
                                if let Some(Step::Char(c)) = self.steps.get(s + 1) {
                                    while text.get(a) != Some(c) && more(a) {
                                        a += 1;
                                    }
                                }
                                marks.push(Mark::Run { step: s, least, at: a });
                                (step, at) = (s + 1, a);
                                break;
                            }
                        }
                        Step::Again { count, groups, .. } => {
                            self.turn(marks, notes, counts + count, a, groups);
                            (step, at) = (s + 1, a);
                            break;
                        }
                        _ => unreachable!("only loops leave such marks"),
                    },
                }
            }
        }
    }

    /// Starts a turn of a loop at `at`.
    fn turn(
        &self,
        marks: &mut Vec<Mark>,
        notes: &mut [usize],
        k: usize,
        at: usize,
        groups: &Range<usize>,
    ) {
        marks.push(Mark::Saved(k, notes[k]));
        notes[k] += 1;
        marks.push(Mark::Saved(k + 1, notes[k + 1]));
        notes[k + 1] = at;
        // The groups inside have matched nothing in this turn.
        let first = groups.start * 2 + 2;
        for (k, n) in notes[first..groups.end * 2 + 2].iter_mut().enumerate() {
            if *n != NOWHERE {
                marks.push(Mark::Saved(first + k, *n));
                *n = NOWHERE;
            }
        }
    }
}

/// Adds what `node` may start with to `first`. True if it may take nothing.
fn starts(node: &Node, first: &mut Set) -> bool {
    match node {
        Node::Set(s) => {
            first.join(s);
            false
        }
        Node::Start | Node::End | Node::LineStart | Node::LineEnd => true,
        Node::Edge(_) | Node::Ahead(..) => true,
        Node::Back(_) => {
            first.join(&Set::all());
            true
        }
        Node::Group(_, node) => starts(node, first),
        Node::Row(row) => row.iter().all(|n| starts(n, first)),
        Node::Any(all) => {
            // Each of them, whatever those before it said.
            let empty: Vec<bool> = all.iter().map(|n| starts(n, first)).collect();
            empty.contains(&true)
        }
        Node::Again { node, min, max, .. } => *max == 0 || starts(node, first) || *min == 0,
    }
}

/// Whether a match can only be at the start of the text.
fn is_fixed(node: &Node) -> bool {
    match node {
        Node::Start => true,
        Node::Group(_, node) => is_fixed(node),
        Node::Row(row) => row.first().is_some_and(is_fixed),
        Node::Any(all) => all.iter().all(is_fixed),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a pattern finds from each place on, as `regress` and as Spark
    /// have it. `None` if Spark does not take the pattern.
    fn both(source: &str, flags: &str, text: &str) -> Option<()> {
        let spark = Spark::new(source, flags)?;
        let other = regress::Regex::with_flags(source, flags)
            .unwrap_or_else(|e| panic!("only Spark reads /{source}/{flags}: {e}"));
        let text: Vec<u16> = text.encode_utf16().collect();
        let mut desk = Desk::default();
        for from in 0..=text.len() {
            let found = other.find_from_ucs2(&text, from).next();
            let found = found.map(|m| {
                let groups = m.groups().map(|g| g.map(|g| (g.start, g.end)));
                groups.collect::<Vec<_>>()
            });
            let mine = spark.find(&text, from, false, &mut desk);
            let mine = mine.then(|| spark.found(&desk).collect::<Vec<_>>());
            assert_eq!(mine, found, "/{source}/{flags} in {text:?} from {from}");
            let there = spark.find(&text, from, true, &mut desk);
            let starts = found.is_some_and(|m| m[0].is_some_and(|m| m.0 == from));
            assert_eq!(there, starts, "/{source}/y in {text:?} at {from}");
        }
        Some(())
    }

    #[test]
    fn finds_what_the_other_finds() {
        let texts = [
            "",
            "aaab",
            "foo.bar(1, 'x') /* c */ // d\n  next_line = \"q\\\"r\";",
            "<a href=\"x\" b='c'>Text &amp; more</a><br/>",
            "2024-01-02T03:04:05Z 1e10 -3.5 0x1F",
            "\u{a0}\u{2028}é ü\u{3000}xyzzy XYZZY",
        ];
        let patterns = [
            ("a*?b", ""),
            ("(a*)*", ""),
            ("(a|ab)(c|bcd)(d*)", ""),
            ("(?:a|b)+?b", ""),
            (r"(?:\s|\/\/.*|\/\*[^]*?\*\/)*", ""),
            (r"[\w$]+(?=\()", ""),
            (r"(\w)\1", ""),
            (r#"^\s*<(\w+)((?:\s+[\w-]+(?:\s*=\s*(?:'[^']*'|"[^"]*"))?)*)\s*(\/?)>"#, ""),
            (r"<\/?([a-z]+)[^>]*>", "i"),
            (r"(\d{4})-(\d\d)-(\d{1,2})(?:T|$)", ""),
            (r"-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?", ""),
            (r"\b\w+\b", ""),
            (r"\B.", "s"),
            (r"^.*$", "m"),
            (r"(?!foo)\b[a-z]{2,3}", "i"),
            (r"(?=(a+))a*b\1", ""),
            (r"(z)((a+)?(b+)?(c))*", ""),
            (r"[^\s\S]|[^]", ""),
            (r"xyz{2}y", "i"),
            (r"[\w.-]+", ""),
            (r"(?:a?){3}b", ""),
            (r"(?:){2,}a", ""),
            (r"(a?)*?b", ""),
            (r#"'(?:[^'\\\n]|\\.)*'|"(?:[^"\\]|\\[^])*""#, ""),
            ("a{0}b", ""),
            (r"\s+$", ""),
            (r"((?:foo|bar)\.?)+", ""),
            (r"(?:(a)|b)*", ""),
            (r"(?:a*?)*?c", ""),
            ("$^", "m"),
        ];
        for (source, flags) in patterns {
            for text in texts {
                both(source, flags, text).unwrap_or_else(|| panic!("not for /{source}/{flags}"));
            }
        }
    }
}
