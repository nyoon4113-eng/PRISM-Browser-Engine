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
    /// `:nth-child(an+b of S)`: the element matches one of the selectors,
    /// and is item `a*n + b` of the siblings that do.
    NthOf {
        a: i32,
        b: i32,
        from_end: bool,
        list: Vec<Selector>,
    },
    /// `:only-child` (or `:only-of-type`): first and last at once.
    Only {
        of_type: bool,
    },
    Root,
    /// `:scope`: what a script asks from (see [`in_scope`]), or else the root.
    Scope,
    /// `:checked`, `:disabled` and `:enabled`. The page keeps what a visitor
    /// changes in the attributes.
    Checked,
    Disabled(bool),
    Empty,
    /// `:link`: a link, which PRISM treats as never visited.
    Link,
    /// `:not(...)`.
    Not(Vec<Selector>),
    /// `:is(...)` and `:where(...)`: any of the selectors matches.
    /// `:where()` adds nothing to the specificity (`zero`).
    Is {
        list: Vec<Selector>,
        zero: bool,
    },
    /// `:has(...)`: some element placed as each relative selector says,
    /// from the element (inside it, by default), matches it.
    Has(Vec<(Combinator, Selector)>),
    /// `:defined`: every element but a custom one like `<my-menu>`, which
    /// only a script can define.
    Defined,
    /// Pseudo-classes for states PRISM does not have yet, like `:hover`.
    Never,
    /// `:hover`, `:active`, `:focus` and the like: one of the bits of
    /// [`state`] that the page's [`Dom::state`] holds.
    State(u8),
}

/// The bits of [`Dom::state`] as style sheets read them.
pub mod state {
    pub const HOVER: u8 = 1;
    pub const ACTIVE: u8 = 2;
    pub const FOCUS: u8 = 4;
    pub const FOCUS_VISIBLE: u8 = 8;
    pub const FOCUS_WITHIN: u8 = 16;
    /// The part of the page its address names.
    pub const TARGET: u8 = 32;
}

/// The name that stands for an element's state among those rules test.
pub(crate) const STATE: &str = ":state";

thread_local! {
    /// The element that `:scope` is, while a script looks for others.
    static SCOPE: std::cell::Cell<Option<NodeId>> = const { std::cell::Cell::new(None) };
}

/// Does `f` with `:scope` being `node`, if that is an element.
pub(crate) fn in_scope<T>(dom: &Dom, node: NodeId, f: impl FnOnce() -> T) -> T {
    SCOPE.set((dom.kind(node) == NodeKind::Element).then_some(node));
    let done = f();
    SCOPE.set(None);
    done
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
        "defined" => Pseudo::Defined,
        "scope" => Pseudo::Scope,
        "checked" => Pseudo::Checked,
        "disabled" => Pseudo::Disabled(true),
        "enabled" => Pseudo::Disabled(false),
        "hover" => Pseudo::State(state::HOVER),
        "active" => Pseudo::State(state::ACTIVE),
        "focus" => Pseudo::State(state::FOCUS),
        "focus-visible" => Pseudo::State(state::FOCUS_VISIBLE),
        "focus-within" => Pseudo::State(state::FOCUS_WITHIN),
        "target" => Pseudo::State(state::TARGET),
        "visited" | "placeholder-shown" => Pseudo::Never,
        // States no element is in when a page first loads, and `:host`,
        // which only matches a shadow tree's host (PRISM has none). They
        // must still be known, or `:root, :host { ... }` would be thrown
        // away whole.
        "host" | "autofill" | "-webkit-autofill" | "fullscreen" | "modal" | "popover-open"
        | "user-invalid" | "user-valid" | "playing" | "paused" => Pseudo::Never,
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
    /// Whether it can never match, like `p::first-line`, because PRISM does
    /// not make boxes for that pseudo-element.
    pub never: bool,
    /// The box it styles: [`ELEMENT`] for the element itself, or
    /// [`BEFORE`] or [`AFTER`] for `p::before` and `p::after`.
    pub pseudo: u8,
}

/// A selector that styles the element itself.
pub const ELEMENT: u8 = 0;
/// A selector that styles the box made by `::before`.
pub const BEFORE: u8 = 1;
/// A selector that styles the box made by `::after`.
pub const AFTER: u8 = 2;
/// A pseudo-element PRISM makes no box for, or one in the wrong place.
const OTHER: u8 = 255;

/// The relative selectors of `:has()`, like `> img, + p, .icon`: each
/// with the combinator that joins it to the element (a descendant when
/// none is written). Pseudo-elements and `:has()` inside `:has()` are not
/// allowed, as CSS says.
fn has(toks: &[Tok]) -> Option<Vec<(Combinator, Selector)>> {
    let mut list = Vec::new();
    let mut rest = toks;
    loop {
        let end = top_level(rest, |t| t == &Tok::Comma);
        let mut part = &rest[..end];
        while part.first() == Some(&Tok::Space) {
            part = &part[1..];
        }
        let lead = match part.first() {
            Some(Tok::Delim('>')) => Combinator::Child,
            Some(Tok::Delim('+')) => Combinator::Next,
            Some(Tok::Delim('~')) => Combinator::Later,
            _ => Combinator::Descendant,
        };
        if lead != Combinator::Descendant {
            part = &part[1..];
        }
        let sel = parse(part)?;
        let nested = sel
            .compounds
            .iter()
            .any(|c| c.pseudos.iter().any(|p| matches!(p, Pseudo::Has(_))));
        if sel.never || sel.pseudo != ELEMENT || nested {
            return None;
        }
        list.push((lead, sel));
        if end == rest.len() {
            return Some(list);
        }
        rest = &rest[end + 1..];
    }
}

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
    let mut pseudo = ELEMENT;
    loop {
        // A pseudo-element must be in the last compound.
        if pseudo != ELEMENT {
            pseudo = OTHER;
        }
        compounds.push(p.compound(&mut pseudo)?);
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
    let specificity = compounds.iter().map(Compound::specificity).sum();
    let ancestor_hashes = ancestor_hashes(&compounds, &combinators);
    Some(Selector {
        compounds,
        combinators,
        specificity,
        ancestor_hashes,
        never: pseudo == OTHER,
        pseudo: if pseudo == OTHER { ELEMENT } else { pseudo },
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

    fn compound(&mut self, pseudo: &mut u8) -> Option<Compound> {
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
                        Tok::Ident(name) => pseudo_element(name, pseudo),
                        Tok::Function(_) => {
                            _ = self.block();
                            *pseudo = OTHER;
                        }
                        _ => return None,
                    },
                    Tok::Ident(name) => match plain_pseudo(name, pseudo) {
                        Some(p) => c.pseudos.push(p),
                        None if *pseudo != ELEMENT => {}
                        None => return None,
                    },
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

/// Notes the pseudo-element `name` in `pseudo`. A second one, or one
/// with anything after it, is [`OTHER`].
fn pseudo_element(name: &str, pseudo: &mut u8) {
    *pseudo = match (*pseudo, name.to_ascii_lowercase().as_str()) {
        (ELEMENT, "before") => BEFORE,
        (ELEMENT, "after") => AFTER,
        _ => OTHER,
    };
}

/// A pseudo-class, or `None` for one PRISM does not know. Old one-colon
/// spellings of pseudo-elements go to [`pseudo_element`]; a pseudo-class
/// after a pseudo-element (like `::before:hover`) is none PRISM can
/// match, so it is noted as [`OTHER`].
fn plain_pseudo(name: &str, pseudo: &mut u8) -> Option<Pseudo> {
    let name = name.to_ascii_lowercase();
    if ["before", "after", "first-line", "first-letter"].contains(&name.as_str()) {
        pseudo_element(&name, pseudo);
        return None;
    }
    if *pseudo != ELEMENT {
        *pseudo = OTHER;
        return None;
    }
    named_pseudo(&name)
}

fn function_pseudo(name: &str, args: &[Tok]) -> Option<Pseudo> {
    let name = name.to_ascii_lowercase();
    if name == "not" {
        let list = parse_list(args)?;
        if list.iter().any(|s| s.never || s.pseudo != ELEMENT) {
            return None;
        }
        return Some(Pseudo::Not(list));
    }
    if matches!(name.as_str(), "is" | "where" | "matches" | "-webkit-any") {
        return Some(Pseudo::Is {
            list: forgiving(args),
            zero: name == "where",
        });
    }
    if matches!(name.as_str(), "host" | "host-context") {
        return Some(Pseudo::Never);
    }
    if name == "has" {
        return has(args).map(Pseudo::Has);
    }
    let (from_end, of_type) = match name.as_str() {
        "nth-child" => (false, false),
        "nth-last-child" => (true, false),
        "nth-of-type" => (false, true),
        "nth-last-of-type" => (true, true),
        _ => return None,
    };
    let of = top_level(
        args,
        |t| matches!(t, Tok::Ident(w) if w.eq_ignore_ascii_case("of")),
    );
    let (a, b) = an_plus_b(&args[..of])?;
    if let Some(list) = args.get(of + 1..) {
        let list = parse_list(list)?;
        if of_type || list.iter().any(|s| s.pseudo != ELEMENT) {
            return None;
        }
        return Some(Pseudo::NthOf {
            a,
            b,
            from_end,
            list,
        });
    }
    Some(Pseudo::Nth {
        a,
        b,
        from_end,
        of_type,
    })
}

/// A selector list in `:is()` or `:where()`, where a bad selector is left
/// out instead of spoiling the list (Selectors 4, section 4.2).
fn forgiving(toks: &[Tok]) -> Vec<Selector> {
    let mut list = Vec::new();
    let mut rest = toks;
    loop {
        let end = top_level(rest, |t| t == &Tok::Comma);
        list.extend(parse(&rest[..end]).filter(|s| !s.never && s.pseudo == ELEMENT));
        match rest.get(end + 1..) {
            Some(more) => rest = more,
            None => return list,
        }
    }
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
    /// as its most specific argument.
    fn specificity(&self) -> u32 {
        let ids = u32::from(self.id.is_some());
        let tags = u32::from(self.tag.is_some());
        let classes = self.classes.len() + self.attrs.len();
        let mut total = (ids << 20) + ((classes as u32) << 10) + tags;
        for pseudo in &self.pseudos {
            total += match pseudo {
                Pseudo::Not(list) | Pseudo::Is { list, zero: false } => {
                    list.iter().map(|s| s.specificity).max().unwrap_or(0)
                }
                Pseudo::Has(list) => list.iter().map(|(_, s)| s.specificity).max().unwrap_or(0),
                Pseudo::Is { zero: true, .. } => 0,
                Pseudo::NthOf { list, .. } => {
                    (1 << 10) + list.iter().map(|s| s.specificity).max().unwrap_or(0)
                }
                _ => 1 << 10,
            };
        }
        total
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
                Pseudo::Checked => {
                    for name in ["checked", "selected"] {
                        f(bloom::hash(bloom::ATTR, name));
                    }
                }
                Pseudo::Disabled(_) => f(bloom::hash(bloom::ATTR, "disabled")),
                Pseudo::State(_) => f(bloom::hash(bloom::ATTR, STATE)),
                Pseudo::Not(list) | Pseudo::Is { list, .. } | Pseudo::NthOf { list, .. } => {
                    for s in list {
                        s.compounds.iter().for_each(|c| c.attr_names(f));
                    }
                }
                Pseudo::Has(list) => {
                    for (_, s) in list {
                        s.compounds.iter().for_each(|c| c.attr_names(f));
                    }
                }
                _ => {}
            }
        }
    }

    /// Whether this compound asks for the state of an element that has the
    /// names `el` has.
    fn asks_state(&self, el: NodeId, dom: &Dom) -> bool {
        self.names_match(el, dom)
            && self.pseudos.iter().any(|p| match p {
                Pseudo::State(_) => true,
                Pseudo::Not(list) | Pseudo::Is { list, .. } | Pseudo::NthOf { list, .. } => {
                    list.iter().any(|s| s.asks_state(el, dom))
                }
                Pseudo::Has(list) => list.iter().any(|(_, s)| s.has_state()),
                _ => false,
            })
    }

    fn has_state(&self) -> bool {
        self.pseudos.iter().any(|p| match p {
            Pseudo::State(_) => true,
            Pseudo::Not(list) | Pseudo::Is { list, .. } | Pseudo::NthOf { list, .. } => {
                list.iter().any(Selector::has_state)
            }
            Pseudo::Has(list) => list.iter().any(|(_, s)| s.has_state()),
            _ => false,
        })
    }

    /// Whether the compound needs the element's place among its siblings.
    pub fn structural(&self) -> bool {
        self.pseudos.iter().any(|p| match p {
            // `:has()` looks at what is inside and after the element.
            Pseudo::Nth { .. }
            | Pseudo::NthOf { .. }
            | Pseudo::Only { .. }
            | Pseudo::Empty
            | Pseudo::Has(_) => true,
            Pseudo::Not(list) | Pseudo::Is { list, .. } => list.iter().any(Selector::structural),
            _ => false,
        })
    }

    fn matches(&self, el: NodeId, dom: &Dom) -> bool {
        self.names_match(el, dom) && self.pseudos_match(el, dom)
    }

    fn pseudos_match(&self, el: NodeId, dom: &Dom) -> bool {
        self.pseudos.iter().all(|p| p.matches(el, dom))
    }

    /// Whether it needs at most one name of an element.
    pub fn one_name(&self) -> bool {
        let names = usize::from(self.tag.is_some()) + usize::from(self.id.is_some());
        names + self.classes.len() + self.attrs.len() <= 1 && self.attrs.is_empty()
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
    fn matches(&self, el: NodeId, dom: &Dom) -> bool {
        let Some(value) = dom
            .attrs(el)
            .find(|(n, _)| n.eq_ignore_ascii_case(&self.name))
            .map(|(_, v)| v)
        else {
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

/// Whether `place`, counted from 1, is one of `a*n + b`.
fn nth_holds(a: i32, b: i32, place: i32) -> bool {
    match a {
        0 => place == b,
        a => (place - b) % a == 0 && (place - b) / a >= 0,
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
            } => nth_holds(a, b, place(el, dom, from_end, of_type)),
            Pseudo::NthOf {
                a,
                b,
                from_end,
                ref list,
            } => {
                let fits = |n: NodeId| list.iter().any(|s| s.matches(n, dom));
                let Some(parent) = dom.parent(el).filter(|_| fits(el)) else {
                    return false;
                };
                let siblings = dom
                    .children(parent)
                    .filter(|&n| dom.kind(n) == NodeKind::Element && fits(n));
                let place = match from_end {
                    false => siblings.take_while(|&n| n != el).count(),
                    true => siblings.skip_while(|&n| n != el).skip(1).count(),
                };
                nth_holds(a, b, place as i32 + 1)
            }
            Pseudo::Only { of_type } => {
                place(el, dom, false, of_type) == 1 && place(el, dom, true, of_type) == 1
            }
            Pseudo::Scope if SCOPE.get().is_some() => SCOPE.get() == Some(el),
            Pseudo::Checked => match dom.name(el) {
                "option" => dom.attr(el, "selected").is_some(),
                "input" => dom.attr(el, "checked").is_some(),
                _ => false,
            },
            Pseudo::Disabled(yes) => {
                let can = matches!(
                    dom.name(el),
                    "button" | "input" | "select" | "textarea" | "option" | "optgroup" | "fieldset"
                );
                can && dom.attr(el, "disabled").is_some() == yes
            }
            Pseudo::Root | Pseudo::Scope => dom
                .parent(el)
                .is_some_and(|p| dom.kind(p) == NodeKind::Document),
            // Comments don't count: `<p><!-- x --></p>` is empty.
            Pseudo::Empty => !dom
                .children(el)
                .any(|c| matches!(dom.kind(c), NodeKind::Element | NodeKind::Text)),
            Pseudo::Link => matches!(dom.name(el), "a" | "area") && dom.attr(el, "href").is_some(),
            Pseudo::Not(ref list) => !list.iter().any(|s| s.matches(el, dom)),
            Pseudo::Is { ref list, .. } => list.iter().any(|s| s.matches(el, dom)),
            Pseudo::Has(ref list) => list.iter().any(|(lead, s)| {
                let element = |n: &NodeId| dom.kind(*n) == NodeKind::Element;
                // Where the elements it may find are: inside `el`, or in or
                // after the siblings after it.
                let inside = || dom.descendants(el).filter(element);
                let after = || {
                    std::iter::successors(dom.next_sibling(el), |&n| dom.next_sibling(n))
                        .filter(element)
                        .flat_map(|n| std::iter::once(n).chain(dom.descendants(n).filter(element)))
                };
                let anchor = Some((el, *lead));
                match lead {
                    Combinator::Child | Combinator::Descendant => {
                        inside().any(|x| !s.never && s.match_from(0, x, dom, anchor))
                    }
                    Combinator::Next | Combinator::Later => {
                        after().any(|x| !s.never && s.match_from(0, x, dom, anchor))
                    }
                }
            }),
            Pseudo::Defined => !dom.name(el).contains('-'),
            Pseudo::State(bits) => dom.state(el) & bits != 0,
            Pseudo::Never => false,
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
    /// The specificity in 24 bits, 8 for each count (counts past 255 stay
    /// at 255), for the cascade's sort key.
    pub fn packed(&self) -> u32 {
        let part = |shift: u32| (self.specificity >> shift & 0x3ff).min(255);
        part(20) << 16 | part(10) << 8 | part(0)
    }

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

    /// False means no element whose ancestors' names are in `ancestors`
    /// can match.
    pub fn may_match_below(&self, ancestors: &Bloom) -> bool {
        self.ancestor_hashes
            .iter()
            .all(|&h| ancestors.may_contain(h))
    }

    /// Whether some part of it asks for the state of an element.
    pub fn has_state(&self) -> bool {
        self.compounds.iter().any(Compound::has_state)
    }

    /// Whether the state of `el` may decide if it matches something.
    pub fn asks_state(&self, el: NodeId, dom: &Dom) -> bool {
        self.compounds.iter().any(|c| c.asks_state(el, dom))
    }

    pub fn matches(&self, el: NodeId, dom: &Dom) -> bool {
        !self.never && self.match_from(0, el, dom, None)
    }

    /// [`Selector::matches`] for an `el` already known to have the names
    /// the last compound needs.
    pub fn matches_named(&self, el: NodeId, dom: &Dom) -> bool {
        !self.never
            && self.compounds[0].pseudos_match(el, dom)
            && self.match_outer(0, el, dom, None)
    }

    /// Whether compound `i` and the ones past it match from `el`. With an
    /// `anchor` (a `:has()` element and how its relative selector joins
    /// it), the last compound's element must be joined to it that way.
    fn match_from(
        &self,
        i: usize,
        el: NodeId,
        dom: &Dom,
        anchor: Option<(NodeId, Combinator)>,
    ) -> bool {
        self.compounds[i].matches(el, dom) && self.match_outer(i, el, dom, anchor)
    }

    /// Whether the compounds past `i` match around `el`, which matches
    /// compound `i`.
    fn match_outer(
        &self,
        i: usize,
        el: NodeId,
        dom: &Dom,
        anchor: Option<(NodeId, Combinator)>,
    ) -> bool {
        let Some(&combinator) = self.combinators.get(i) else {
            let Some((a, lead)) = anchor else {
                return true;
            };
            let element = |n: &NodeId| dom.kind(*n) == NodeKind::Element;
            return match lead {
                Combinator::Child => dom.parent(el) == Some(a),
                Combinator::Descendant => {
                    std::iter::successors(dom.parent(el), |&p| dom.parent(p)).any(|p| p == a)
                }
                Combinator::Next => {
                    std::iter::successors(dom.prev_sibling(el), |&n| dom.prev_sibling(n))
                        .find(element)
                        == Some(a)
                }
                Combinator::Later => {
                    std::iter::successors(dom.prev_sibling(el), |&n| dom.prev_sibling(n))
                        .any(|n| n == a)
                }
            };
        };
        let element = |n: &NodeId| dom.kind(*n) == NodeKind::Element;
        match combinator {
            Combinator::Child => dom
                .parent(el)
                .filter(element)
                .is_some_and(|p| self.match_from(i + 1, p, dom, anchor)),
            Combinator::Descendant => std::iter::successors(dom.parent(el), |&p| dom.parent(p))
                .take_while(element)
                .any(|p| self.match_from(i + 1, p, dom, anchor)),
            Combinator::Next => {
                std::iter::successors(dom.prev_sibling(el), |&s| dom.prev_sibling(s))
                    .find(element)
                    .is_some_and(|s| self.match_from(i + 1, s, dom, anchor))
            }
            Combinator::Later => {
                std::iter::successors(dom.prev_sibling(el), |&s| dom.prev_sibling(s))
                    .filter(element)
                    .any(|s| self.match_from(i + 1, s, dom, anchor))
            }
        }
    }
}
