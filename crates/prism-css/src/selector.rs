// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Selectors: reading them, and matching them against elements.
//!
//! A selector like `nav ul > li.item` is a chain of *compounds* (`nav`,
//! `ul`, `li.item`) joined by *combinators* (a space means "inside", `>`
//! means "a child of"). PRISM stores the chain backwards and matches it
//! right to left: first "is this element an `li.item`?", which fails
//! for almost every element, and only then walks up the tree.

use crate::bloom::{self, Bloom};
use crate::shadow::{HOST, SCOPE, Tree};
use crate::tokens::Tok;
use crate::values::block_len;
use prism_dom::{Dom, NodeId, NodeKind};

/// How two compounds in a selector are related.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Combinator {
    /// `a b`: b is somewhere inside a.
    Descendant,
    /// `a > b`: b is a child of a.
    Child,
    /// `a + b`: b comes right after a.
    Next,
    /// `a ~ b`: b comes somewhere after a.
    Later,
}

/// One compound: everything one element must be, like `li.item[href]`.
#[derive(Debug, Default)]
pub(crate) struct Compound {
    pub tag: Option<Box<str>>,
    pub id: Option<Box<str>>,
    pub classes: Vec<Box<str>>,
    attrs: Vec<AttrTest>,
    pseudos: Vec<Pseudo>,
}

/// `[name]`, or `[name op value]` where op is `=`, `~=`, `|=`, `^=`, `$=`
/// or `*=` (by its first character).
#[derive(Debug)]
pub(crate) struct AttrTest {
    pub name: Box<str>,
    test: Option<(char, Box<str>)>,
    ignore_case: bool,
}

#[derive(Debug)]
enum Pseudo {
    /// `:nth-child(an+b)` and friends: the element is item `a*n + b` of
    /// its siblings, counted from the end if `from_end`, and counting only
    /// siblings with the same tag if `of_type`. `:first-child` is
    /// `nth-child(1)`.
    Nth {
        a: i32,
        b: i32,
        from_end: bool,
        of_type: bool,
    },
    /// `:only-child` (or `:only-of-type`): first and last at once.
    Only {
        of_type: bool,
    },
    Root,
    Empty,
    /// `:link`: a link, which PRISM treats as never visited.
    Link,
    /// `:not(...)`.
    Not(Vec<Selector>),
    /// `:is(...)` (old names `:matches()` and `:-webkit-any()`), and
    /// `:where(...)`, which is the same but adds nothing to specificity.
    Is {
        list: Vec<Selector>,
        counts: bool,
    },
    /// Pseudo-classes for states PRISM does not have yet, like `:hover`.
    Never,
    /// The state of a form control, read from its attributes.
    Form(Form),
}

#[derive(Debug, Clone, Copy)]
enum Form {
    /// `:enabled`: a control without `disabled`.
    Enabled,
    /// `:disabled`: a control with `disabled`.
    Disabled,
    /// `:checked`: a ticked box or radio button, or a chosen `<option>`.
    Checked,
    /// `:placeholder-shown`: an empty field showing its `placeholder`.
    PlaceholderShown,
}

impl Form {
    /// The attributes the state depends on.
    const ATTRS: [&str; 6] = [
        "disabled",
        "checked",
        "selected",
        "type",
        "placeholder",
        "value",
    ];

    fn matches(self, el: NodeId, dom: &Dom) -> bool {
        let name = dom.name(el);
        let control = matches!(
            name,
            "button" | "input" | "select" | "textarea" | "optgroup" | "option" | "fieldset"
        );
        let has = |a: &str| dom.attr(el, a).is_some();
        match self {
            Form::Enabled => control && !has("disabled"),
            Form::Disabled => control && has("disabled"),
            Form::Checked => match name {
                "input" => {
                    let kind = dom.attr(el, "type").unwrap_or("");
                    has("checked")
                        && (kind.eq_ignore_ascii_case("checkbox")
                            || kind.eq_ignore_ascii_case("radio"))
                }
                "option" => has("selected"),
                _ => false,
            },
            Form::PlaceholderShown => {
                let empty = match name {
                    "input" => dom.attr(el, "value").is_none_or(str::is_empty),
                    "textarea" => dom.first_child(el).is_none(),
                    _ => false,
                };
                empty && has("placeholder")
            }
        }
    }
}

/// Plain pseudo-classes, by name.
fn named_pseudo(name: &str) -> Option<Pseudo> {
    Some(match name {
        "first-child" => nth(0, 1, false, false),
        "last-child" => nth(0, 1, true, false),
        "first-of-type" => nth(0, 1, false, true),
        "last-of-type" => nth(0, 1, true, true),
        "only-child" => Pseudo::Only { of_type: false },
        "only-of-type" => Pseudo::Only { of_type: true },
        "root" => Pseudo::Root,
        "empty" => Pseudo::Empty,
        "link" | "any-link" => Pseudo::Link,
        "enabled" => Pseudo::Form(Form::Enabled),
        "disabled" => Pseudo::Form(Form::Disabled),
        "checked" => Pseudo::Form(Form::Checked),
        "placeholder-shown" => Pseudo::Form(Form::PlaceholderShown),
        "visited" | "hover" | "active" | "focus" | "focus-visible" | "focus-within" | "target" => {
            Pseudo::Never
        }
        _ => return None,
    })
}

fn nth(a: i32, b: i32, from_end: bool, of_type: bool) -> Pseudo {
    Pseudo::Nth {
        a,
        b,
        from_end,
        of_type,
    }
}

/// A bucket of rules in the cascade: an element looks only in the buckets
/// of its own id, classes, tag and attribute names (and `:root`'s, for the
/// root), and in the one for rules that have no key.
pub(crate) enum Key {
    Id(Box<str>),
    Class(Box<str>),
    Tag(Box<str>),
    /// An attribute's name, in lower case.
    Attr(Box<str>),
    Root,
}

/// A selector, stored right to left: `compounds[0]` is the element being
/// styled, and `combinators[i]` joins `compounds[i]` to `compounds[i + 1]`.
#[derive(Debug)]
pub(crate) struct Selector {
    pub compounds: Vec<Compound>,
    combinators: Vec<Combinator>,
    /// How specific it is: (ids, classes, tags) packed into one number,
    /// so a plain comparison orders selectors the way CSS does.
    pub specificity: u32,
    /// Hashes of names its ancestors must have, for the Bloom filter.
    pub ancestor_hashes: Vec<u32>,
    /// Whether it can never match, like `p::first-line`, because PRISM
    /// does not make boxes for that pseudo-element.
    pub never: bool,
    /// The pseudo-element it styles: [`ELEMENT`] for the element itself,
    /// [`BEFORE`] or [`AFTER`] for the boxes `content` puts around it.
    pub pseudo: u8,
}

impl Selector {
    /// Keeps the selector inside one tree of the page (see [`Tree`]).
    /// Each added test counts like a class, the same for every rule of
    /// the sheet, so their order stays as it was.
    pub(crate) fn scope(&mut self, tree: &Tree) {
        let mut add = |c: &mut Compound, test| {
            c.attrs.push(test);
            self.specificity += 1 << 10;
        };
        match tree {
            Tree::Document => {}
            Tree::Outer => add(&mut self.compounds[0], AttrTest::absent(SCOPE)),
            Tree::Shadow(id) => {
                for c in &mut self.compounds {
                    if !c.attrs.iter().any(|a| &*a.name == HOST) {
                        add(c, AttrTest::equals(SCOPE, id));
                    }
                }
            }
        }
    }
}

/// The element itself, not a pseudo-element.
pub const ELEMENT: u8 = 0;
/// `::before`: a box at the start of the element.
pub const BEFORE: u8 = 1;
/// `::after`: a box at the end of the element.
pub const AFTER: u8 = 2;

/// Reads a comma-separated selector list. One bad selector spoils the
/// whole list, as CSS says.
pub(crate) fn parse_list(toks: &[Tok]) -> Option<Vec<Selector>> {
    let mut list = Vec::new();
    let mut rest = toks;
    loop {
        let end = top_level(rest, |t| t == &Tok::Comma);
        list.push(parse(&rest[..end])?);
        if end == rest.len() {
            return Some(list);
        }
        rest = &rest[end + 1..];
    }
}

/// Reads the list inside `:is()` or `:where()`, which forgives: a bad
/// selector is dropped and the others still count.
fn parse_forgiving(toks: &[Tok]) -> Vec<Selector> {
    let mut list = Vec::new();
    let mut rest = toks;
    loop {
        let end = top_level(rest, |t| t == &Tok::Comma);
        list.extend(parse(&rest[..end]));
        if end == rest.len() {
            return list;
        }
        rest = &rest[end + 1..];
    }
}

/// The place of the first token at nesting depth 0 that passes `stop`.
pub(crate) fn top_level(toks: &[Tok], stop: impl Fn(&Tok) -> bool) -> usize {
    let mut i = 0;
    while i < toks.len() {
        match &toks[i] {
            t if stop(t) => return i,
            Tok::Function(_) | Tok::Open(_) => i += block_len(&toks[i + 1..]) + 1,
            _ => {}
        }
        i += 1;
    }
    toks.len()
}

fn parse(toks: &[Tok]) -> Option<Selector> {
    let mut p = Reader { toks, pos: 0 };
    p.skip_space();
    let mut compounds = Vec::new();
    let mut combinators = Vec::new();
    let mut never = false;
    let mut pseudo = ELEMENT;
    loop {
        // A pseudo-element must be in the last compound.
        never |= pseudo != ELEMENT;
        compounds.push(p.compound(&mut never, &mut pseudo)?);
        let spaced = p.skip_space();
        let combinator = match p.toks.get(p.pos) {
            None => break,
            Some(Tok::Delim('>')) => Combinator::Child,
            Some(Tok::Delim('+')) => Combinator::Next,
            Some(Tok::Delim('~')) => Combinator::Later,
            Some(_) if spaced => {
                combinators.push(Combinator::Descendant);
                continue;
            }
            Some(_) => return None,
        };
        p.pos += 1;
        p.skip_space();
        combinators.push(combinator);
    }
    compounds.reverse();
    combinators.reverse();
    // A state PRISM does not have, like `:hover`, fails every element, so
    // the cascade can leave the whole selector out.
    never |= compounds.iter().any(Compound::never);
    // A pseudo-element counts like a tag.
    let specificity =
        compounds.iter().map(Compound::specificity).sum::<u32>() + u32::from(pseudo != ELEMENT);
    let ancestor_hashes = ancestor_hashes(&compounds, &combinators);
    Some(Selector {
        compounds,
        combinators,
        specificity,
        ancestor_hashes,
        never,
        pseudo,
    })
}

/// Names that ancestors must have: those in compounds reached through a
/// child or descendant step. In `ul > li ~ p` that is `ul`, since it is
/// the parent of the `li` and so of the `p` too. At most four.
fn ancestor_hashes(compounds: &[Compound], combinators: &[Combinator]) -> Vec<u32> {
    let mut hashes = Vec::new();
    for (compound, combinator) in compounds[1..].iter().zip(combinators) {
        if matches!(combinator, Combinator::Child | Combinator::Descendant) {
            compound.names(|h| hashes.push(h));
        }
    }
    hashes.truncate(4);
    hashes
}

struct Reader<'a> {
    toks: &'a [Tok],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn peek(&self) -> Option<&'a Tok> {
        self.toks.get(self.pos)
    }

    fn next(&mut self) -> Option<&'a Tok> {
        let tok = self.peek()?;
        self.pos += 1;
        Some(tok)
    }

    /// Skips spaces and says whether there were any.
    fn skip_space(&mut self) -> bool {
        let start = self.pos;
        while self.peek() == Some(&Tok::Space) {
            self.pos += 1;
        }
        self.pos > start
    }

    /// Right after a function or opening token: the tokens inside it.
    fn block(&mut self) -> &'a [Tok] {
        let rest = &self.toks[self.pos..];
        let len = block_len(rest);
        self.pos += (len + 1).min(rest.len());
        &rest[..len]
    }

    fn compound(&mut self, never: &mut bool, pseudo: &mut u8) -> Option<Compound> {
        let mut c = Compound::default();
        let start = self.pos;
        match self.peek() {
            Some(Tok::Ident(tag)) => {
                c.tag = Some(tag.to_ascii_lowercase().into());
                self.pos += 1;
            }
            Some(Tok::Delim('*')) => self.pos += 1,
            _ => {}
        }
        loop {
            match self.next() {
                Some(Tok::Hash { name, id: true }) => c.id = Some(name.boxed()),
                Some(Tok::Delim('.')) => match self.next()? {
                    Tok::Ident(class) => c.classes.push(class.boxed()),
                    _ => return None,
                },
                Some(Tok::Open('[')) => c.attrs.push(attr_test(self.block())?),
                Some(Tok::Colon) => match self.next()? {
                    // `::before` and other pseudo-elements.
                    Tok::Colon => match self.next()? {
                        Tok::Ident(name) => element_pseudo(name, never, pseudo),
                        Tok::Function(_) => {
                            *never = true;
                            _ = self.block();
                        }
                        _ => return None,
                    },
                    Tok::Ident(name) if is_old_pseudo_element(name) => {
                        element_pseudo(name, never, pseudo);
                    }
                    Tok::Ident(name) => c.pseudos.push(named_pseudo(&name.to_ascii_lowercase())?),
                    Tok::Function(name) => c.pseudos.push(function_pseudo(name, self.block())?),
                    _ => return None,
                },
                // `|` would start a namespace, which PRISM does not support.
                Some(Tok::Delim('|')) => return None,
                Some(_) => {
                    self.pos -= 1;
                    break;
                }
                None => break,
            }
        }
        (self.pos > start).then_some(c)
    }
}

/// The pseudo-elements CSS 2 wrote with one colon, like `:before`.
fn is_old_pseudo_element(name: &str) -> bool {
    ["before", "after", "first-line", "first-letter"]
        .iter()
        .any(|p| name.eq_ignore_ascii_case(p))
}

/// Notes a pseudo-element: `::before` and `::after` are styled; the
/// others, and a second pseudo-element, never match.
fn element_pseudo(name: &str, never: &mut bool, pseudo: &mut u8) {
    let which = match name.to_ascii_lowercase().as_str() {
        "before" => BEFORE,
        "after" => AFTER,
        _ => ELEMENT,
    };
    *never |= which == ELEMENT || *pseudo != ELEMENT;
    *pseudo = which;
}

fn function_pseudo(name: &str, args: &[Tok]) -> Option<Pseudo> {
    let name = name.to_ascii_lowercase();
    match name.as_str() {
        // Pseudo-elements cannot be inside these.
        "not" => {
            let list = parse_list(args)?;
            return (list.iter().all(|s| s.pseudo == ELEMENT)).then_some(Pseudo::Not(list));
        }
        "is" | "matches" | "-webkit-any" | "where" => {
            let mut list = parse_forgiving(args);
            list.retain(|s| s.pseudo == ELEMENT);
            let counts = name != "where";
            return Some(Pseudo::Is { list, counts });
        }
        // States and relations PRISM does not track yet: the selector
        // stays valid, so the rest of its list still applies.
        "has" | "lang" | "dir" | "host" | "host-context" | "state" => {
            return Some(Pseudo::Never);
        }
        _ => {}
    }
    let (from_end, of_type) = match name.as_str() {
        "nth-child" => (false, false),
        "nth-last-child" => (true, false),
        "nth-of-type" => (false, true),
        "nth-last-of-type" => (true, true),
        _ => return None,
    };
    let (a, b) = an_plus_b(args)?;
    Some(Pseudo::Nth {
        a,
        b,
        from_end,
        of_type,
    })
}

/// Reads `an+b`: `odd`, `even`, `3`, `2n`, `-n+3`, `2n + 1`...
fn an_plus_b(args: &[Tok]) -> Option<(i32, i32)> {
    let mut text = String::new();
    for tok in args {
        match tok {
            Tok::Space => {}
            Tok::Ident(s) => text += s,
            Tok::Dimension { value, unit } => text += &format!("{value}{unit}"),
            Tok::Number { value, .. } => {
                if !(text.is_empty() || text.ends_with(['+', '-']) || *value < 0.0) {
                    text.push('+');
                }
                text += &format!("{value}");
            }
            Tok::Delim(c @ ('+' | '-')) => text.push(*c),
            _ => return None,
        }
    }
    let text = text.to_ascii_lowercase();
    match text.as_str() {
        "odd" => return Some((2, 1)),
        "even" => return Some((2, 0)),
        _ => {}
    }
    let Some((a, b)) = text.split_once('n') else {
        return Some((0, text.parse().ok()?));
    };
    let a = match a {
        "" | "+" => 1,
        "-" => -1,
        a => a.parse().ok()?,
    };
    let b = match b {
        "" => 0,
        b => b.strip_prefix('+').unwrap_or(b).parse().ok()?,
    };
    Some((a, b))
}

fn attr_test(toks: &[Tok]) -> Option<AttrTest> {
    let mut input = crate::values::Input::new(toks);
    let Some(Tok::Ident(name)) = input.next() else {
        return None;
    };
    let name = name.to_ascii_lowercase().into();
    let op = match input.next() {
        None => {
            return Some(AttrTest {
                name,
                test: None,
                ignore_case: false,
            });
        }
        Some(Tok::Delim('=')) => '=',
        Some(Tok::Match(c)) => *c,
        Some(_) => return None,
    };
    let value = match input.next()? {
        Tok::Ident(v) | Tok::Str(v) => v.boxed(),
        _ => return None,
    };
    let ignore_case = match input.next() {
        None => false,
        Some(Tok::Ident(flag)) if flag.eq_ignore_ascii_case("i") => true,
        Some(Tok::Ident(flag)) if flag.eq_ignore_ascii_case("s") => false,
        Some(_) => return None,
    };
    input.at_end().then_some(AttrTest {
        name,
        test: Some((op, value)),
        ignore_case,
    })
}

impl Compound {
    /// (ids, classes, tags) packed as `ids << 20 | classes << 10 | tags`.
    /// Attributes and pseudo-classes count as classes, and `:not()` counts
    /// as its most specific argument, like `:is()`; `:where()` counts nothing.
    fn specificity(&self) -> u32 {
        let ids = u32::from(self.id.is_some());
        let tags = u32::from(self.tag.is_some());
        let classes = self.classes.len() + self.attrs.len();
        let mut total = (ids << 20) + ((classes as u32) << 10) + tags;
        for pseudo in &self.pseudos {
            total += match pseudo {
                Pseudo::Not(list) | Pseudo::Is { list, counts: true } => {
                    list.iter().map(|s| s.specificity).max().unwrap_or(0)
                }
                Pseudo::Is { counts: false, .. } => 0,
                _ => 1 << 10,
            };
        }
        total
    }

    /// Adds the keys of the buckets the cascade files this compound under
    /// (see [`Key`]) and says whether they cover every element it can
    /// match. When they don't, the rule goes with those every element
    /// tries, and `out` is left as it was.
    pub(crate) fn keys(&self, out: &mut Vec<Key>) -> bool {
        let key = if let Some(id) = &self.id {
            Key::Id(id.clone())
        } else if let Some(class) = self.classes.first() {
            Key::Class(class.clone())
        } else if let Some(tag) = &self.tag {
            Key::Tag(tag.clone())
        } else if let Some(a) = self
            .attrs
            .iter()
            .find(|a| !matches!(a.test, Some(('!', _))))
        {
            // `:not([name])`, which shadow trees add, matches without it.
            Key::Attr(a.name.to_ascii_lowercase().into())
        } else if self.pseudos.iter().any(|p| matches!(p, Pseudo::Root)) {
            Key::Root
        } else {
            // `:is(.a, b)` matches only what `.a` or `b` matches.
            let start = out.len();
            for p in &self.pseudos {
                if let Pseudo::Is { list, .. } = p {
                    if list.iter().all(|s| s.compounds[0].keys(out)) {
                        return true;
                    }
                    out.truncate(start);
                }
            }
            return false;
        };
        out.push(key);
        true
    }

    /// Whether no element can match, because of a pseudo-class that is
    /// always false here (like `:hover`) or an `:is()` none of whose
    /// selectors can match. `:not()` of those is always true, so it
    /// does not count.
    fn never(&self) -> bool {
        self.pseudos.iter().any(|p| match p {
            Pseudo::Never => true,
            Pseudo::Is { list, .. } => list.iter().all(|s| s.never),
            _ => false,
        })
    }

    /// Calls `f` with the Bloom filter hash of every name this compound
    /// needs: its tag, id and classes.
    pub fn names(&self, mut f: impl FnMut(u32)) {
        if let Some(tag) = &self.tag {
            f(bloom::hash(bloom::TAG, tag));
        }
        if let Some(id) = &self.id {
            f(bloom::hash(bloom::ID, id));
        }
        for class in &self.classes {
            f(bloom::hash(bloom::CLASS, class));
        }
    }

    /// Calls `f` with the change hash of every attribute this compound
    /// reads: ids, classes and attribute names.
    pub fn attr_names(&self, f: &mut dyn FnMut(u32)) {
        if let Some(id) = &self.id {
            f(bloom::hash(bloom::ID, id));
        }
        for class in &self.classes {
            f(bloom::hash(bloom::CLASS, class));
        }
        for attr in &self.attrs {
            f(bloom::hash(bloom::ATTR, &attr.name));
        }
        for pseudo in &self.pseudos {
            match pseudo {
                Pseudo::Link => f(bloom::hash(bloom::ATTR, "href")),
                Pseudo::Form(_) => Form::ATTRS
                    .iter()
                    .for_each(|a| f(bloom::hash(bloom::ATTR, a))),
                Pseudo::Not(list) | Pseudo::Is { list, .. } => {
                    for s in list {
                        s.compounds.iter().for_each(|c| c.attr_names(f));
                    }
                }
                _ => {}
            }
        }
    }

    /// Whether the compound needs the element's place among its siblings.
    pub fn structural(&self) -> bool {
        self.pseudos.iter().any(|p| match p {
            Pseudo::Nth { .. } | Pseudo::Only { .. } | Pseudo::Empty => true,
            Pseudo::Not(list) | Pseudo::Is { list, .. } => list.iter().any(Selector::structural),
            _ => false,
        })
    }

    fn matches(&self, el: NodeId, dom: &Dom) -> bool {
        self.names_match(el, dom) && self.pseudos.iter().all(|p| p.matches(el, dom))
    }

    /// Whether `el` has the tag, id, classes and attributes the compound
    /// needs (leaving out its pseudo-classes).
    pub fn names_match(&self, el: NodeId, dom: &Dom) -> bool {
        if let Some(tag) = &self.tag
            && dom.name(el) != &**tag
        {
            return false;
        }
        if let Some(id) = &self.id
            && dom.id(el) != Some(&**id)
        {
            return false;
        }
        if !self.classes.is_empty()
            && !self
                .classes
                .iter()
                .all(|c| dom.classes(el).any(|x| x == &**c))
        {
            return false;
        }
        self.attrs.iter().all(|a| a.matches(el, dom))
    }
}

impl AttrTest {
    /// `[name="value"]`.
    fn equals(name: &str, value: &str) -> AttrTest {
        AttrTest {
            name: name.into(),
            test: Some(('=', value.into())),
            ignore_case: false,
        }
    }

    /// The element has no attribute `name`, which CSS writes `:not([name])`.
    fn absent(name: &str) -> AttrTest {
        AttrTest {
            name: name.into(),
            test: Some(('!', "".into())),
            ignore_case: false,
        }
    }

    fn matches(&self, el: NodeId, dom: &Dom) -> bool {
        let found = dom
            .attrs(el)
            .find(|(n, _)| n.eq_ignore_ascii_case(&self.name))
            .map(|(_, v)| v);
        if matches!(self.test, Some(('!', _))) {
            return found.is_none();
        }
        let Some(value) = found else {
            return false;
        };
        let Some((op, want)) = &self.test else {
            return true;
        };
        let (value, want) = match self.ignore_case {
            true => (value.to_ascii_lowercase(), want.to_ascii_lowercase()),
            false => (value.to_owned(), want.to_string()),
        };
        match op {
            '=' => value == want,
            '~' => value.split_ascii_whitespace().any(|w| w == want),
            '|' => value == want || value.starts_with(&(want + "-")),
            '^' => !want.is_empty() && value.starts_with(&want),
            '$' => !want.is_empty() && value.ends_with(&want),
            _ => !want.is_empty() && value.contains(&want),
        }
    }
}

impl Pseudo {
    fn matches(&self, el: NodeId, dom: &Dom) -> bool {
        match *self {
            Pseudo::Nth {
                a,
                b,
                from_end,
                of_type,
            } => {
                let place = place(el, dom, from_end, of_type);
                match a {
                    0 => place == b,
                    a => (place - b) % a == 0 && (place - b) / a >= 0,
                }
            }
            Pseudo::Only { of_type } => {
                place(el, dom, false, of_type) == 1 && place(el, dom, true, of_type) == 1
            }
            Pseudo::Root => dom
                .parent(el)
                .is_some_and(|p| dom.kind(p) == NodeKind::Document),
            // Comments don't count: `<p><!-- x --></p>` is empty.
            Pseudo::Empty => !dom
                .children(el)
                .any(|c| matches!(dom.kind(c), NodeKind::Element | NodeKind::Text)),
            Pseudo::Link => matches!(dom.name(el), "a" | "area") && dom.attr(el, "href").is_some(),
            Pseudo::Not(ref list) => !list.iter().any(|s| s.matches(el, dom)),
            Pseudo::Is { ref list, .. } => list.iter().any(|s| s.matches(el, dom)),
            Pseudo::Never => false,
            Pseudo::Form(state) => state.matches(el, dom),
        }
    }
}

/// Which element `el` is among its siblings, counting from 1: from the
/// end if `from_end`, and only siblings with its tag if `of_type`.
fn place(el: NodeId, dom: &Dom, from_end: bool, of_type: bool) -> i32 {
    let step = |n: NodeId| match from_end {
        true => dom.next_sibling(n),
        false => dom.prev_sibling(n),
    };
    let same = |n: &NodeId| {
        dom.kind(*n) == NodeKind::Element && (!of_type || dom.name(*n) == dom.name(el))
    };
    std::iter::successors(Some(el), |&n| step(n))
        .filter(same)
        .count() as i32
}

impl Selector {
    /// Whether the selector looks at more than elements' names,
    /// attributes and ancestors: at siblings (`+`, `~`, `:first-child`
    /// and the like) or at children (`:empty`).
    pub fn structural(&self) -> bool {
        self.combinators
            .iter()
            .any(|c| matches!(c, Combinator::Next | Combinator::Later))
            || self.compounds.iter().any(Compound::structural)
    }

    /// Calls `f(hash, below, after)` for the attribute names that the
    /// selector tests on elements other than the element itself. `below`
    /// says that the element may be below the one with the name, `after`
    /// that it may be after it (or below an element after it).
    pub fn outer_names(&self, f: &mut dyn FnMut(u32, bool, bool)) {
        let (mut below, mut after) = (false, false);
        for (compound, combinator) in self.compounds[1..].iter().zip(&self.combinators) {
            match combinator {
                Combinator::Next | Combinator::Later => after = true,
                _ => below = true,
            }
            compound.attr_names(&mut |h| f(h, below, after));
        }
        // `p:not(.a p)` tests ancestors too.
        for pseudo in &self.compounds[0].pseudos {
            if let Pseudo::Not(list) | Pseudo::Is { list, .. } = pseudo {
                list.iter().for_each(|s| s.outer_names(f));
            }
        }
    }

    /// Whether `el` matches, given the Bloom filter of its ancestors' names.
    pub fn matches_with(&self, el: NodeId, dom: &Dom, ancestors: &Bloom) -> bool {
        self.ancestor_hashes
            .iter()
            .all(|&h| ancestors.may_contain(h))
            && self.matches(el, dom)
    }

    pub fn matches(&self, el: NodeId, dom: &Dom) -> bool {
        !self.never && self.match_from(0, el, dom)
    }

    fn match_from(&self, i: usize, el: NodeId, dom: &Dom) -> bool {
        if !self.compounds[i].matches(el, dom) {
            return false;
        }
        let Some(&combinator) = self.combinators.get(i) else {
            return true;
        };
        let element = |n: &NodeId| dom.kind(*n) == NodeKind::Element;
        match combinator {
            Combinator::Child => dom
                .parent(el)
                .filter(element)
                .is_some_and(|p| self.match_from(i + 1, p, dom)),
            Combinator::Descendant => std::iter::successors(dom.parent(el), |&p| dom.parent(p))
                .take_while(element)
                .any(|p| self.match_from(i + 1, p, dom)),
            Combinator::Next => {
                std::iter::successors(dom.prev_sibling(el), |&s| dom.prev_sibling(s))
                    .find(element)
                    .is_some_and(|s| self.match_from(i + 1, s, dom))
            }
            Combinator::Later => {
                std::iter::successors(dom.prev_sibling(el), |&s| dom.prev_sibling(s))
                    .filter(element)
                    .any(|s| self.match_from(i + 1, s, dom))
            }
        }
    }
}
