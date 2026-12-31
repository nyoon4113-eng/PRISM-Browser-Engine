// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The compiler: turns the syntax tree into register bytecode.
//!
//! Each function gets its own registers, constant pools and feedback
//! slots. Local variables live in registers, except variables that an
//! inner function uses ("captured" variables): those live in scope
//! objects on the heap, so the inner function can still reach them after
//! the outer one returns.

use crate::ast::*;
use crate::feedback::{NO_SLOT, Slot};
use crate::heap::{Atom, FxMap, Heap};
use crate::lexer::SyntaxError;
use crate::ops::{Op, Operand, TABLE, WINDOW};
use crate::parser::{Module, pattern_names};
use crate::value::Value;
use std::cell::Cell;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

/// How many calls and loop turns a function records Rainbow typing colors
/// for. By then its colors have settled: code that ran this often has
/// shown its types, and recording them on every instruction after that
/// would cost a third of Glow's time in hot loops. Colors never change a
/// result, so this only changes what is recorded, not what a script does.
pub const WARM_UP: u32 = 1_000;

/// How often (in calls and loop turns) a warming function checks whether
/// every one of its feedback slots has seen a value, and settles early if
/// so (see `Engine::warm_tick`).
pub const SETTLE_STEP: u32 = 100;

/// Most number literals one function keeps in registers (see `Func::consts`).
const MAX_CONSTS: usize = 16;

/// A `catch` or `finally` handler: if an error happens at a position in
/// `start < pc <= end`, put it in register `reg` and jump to `target`.
#[derive(Debug)]
pub struct Handler {
    pub start: u32,
    pub end: u32,
    pub target: u32,
    pub reg: u8,
}

/// A template with a function before it: its pieces as meant and as written.
pub type Pieces = Vec<(Option<Vec<u16>>, Vec<u16>)>;

/// A compiled function.
#[derive(Debug, Default)]
pub struct Func {
    /// A number unique within the engine; Rainbow typing and Light Trail use it.
    pub id: u32,
    pub name: String,
    /// The line where the function starts.
    pub line: u32,
    pub params: u8,
    /// Number constants, kept in the registers right after the parameters.
    /// A call copies them in when it starts.
    pub consts: Vec<Value>,
    /// Registers below this hold parameters, constants and variables and
    /// start as `undefined`; the rest are temporaries, always written
    /// before they are read, so a call leaves them as they are.
    pub vars_end: u16,
    /// How many registers a call needs.
    pub regs: u16,
    pub arrow: bool,
    pub kind: FnKind,
    pub strict: bool,
    /// It cannot be used with `new`: a method, or not a plain function.
    pub method: bool,
    /// A class's constructor, and whether the class has a parent.
    pub class: bool,
    pub derived: bool,
    /// `f.length`
    pub length: u8,
    /// The register that gets everything the call passed, in an array.
    pub args: Option<u8>,
    pub tagged: Vec<Pieces>,
    pub code: Vec<u8>,
    /// Constant pools.
    pub nums: Vec<f64>,
    pub atoms: Vec<Atom>,
    pub funcs: Vec<Rc<Func>>,
    /// (bytecode offset, line) pairs, in order.
    pub lines: Vec<(u32, u32)>,
    pub handlers: Vec<Handler>,
    /// Rainbow typing feedback and inline caches, one per feedback slot.
    pub slots: Box<[Slot]>,
    /// Calls and loop turns left before this function's colors settle and
    /// Glow stops recording them (see [`WARM_UP`]).
    pub warm: Cell<u32>,
    /// Ray blocks machine code, built once the colors have settled
    /// (`None` inside when Ray has nothing to offer for this function).
    pub ray: std::cell::OnceCell<Option<crate::ray::Ray>>,
    /// Focus machine code, built the first time a settled call asks for it
    /// (`None` inside when this is not a Focus function).
    pub focus: std::cell::OnceCell<Option<crate::focus::Focus>>,
    /// Where the global object keeps each name in `atoms` (`u32::MAX` until
    /// first found). Globals are never deleted, so a place never changes.
    pub globals: Box<[Cell<u32>]>,
    /// What it is written as.
    pub text: Option<Text>,
    /// It is one of the engine's own, and not a script's.
    pub library: bool,
    /// It has no code yet: nobody called it.
    pub asleep: Option<Box<Asleep>>,
}

/// A function that is compiled when it is first called. Most of a big
/// page's functions never are.
pub struct Asleep {
    f: Arc<Function>,
    /// The blocks around it, from the outermost in.
    around: Vec<Rc<Block>>,
    /// The nearest function around it that is no arrow function: what
    /// `this` and `super` go by.
    owner: Option<Owner>,
    aliases: Rc<Aliases>,
    /// What it is itself (see [`FnCtx`]).
    fixed: bool,
    fields: bool,
    /// The function with its code, once it was called.
    pub awake: std::cell::OnceCell<Rc<Func>>,
}

impl std::fmt::Debug for Asleep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "asleep")
    }
}

#[derive(Clone, Copy)]
struct Owner {
    derived: bool,
    fixed: bool,
    fields: bool,
}

/// Compiles a function that was put off.
pub(crate) fn wake(heap: &mut Heap, func: &Func, first_id: u32) -> R<Rc<Func>> {
    let a = func.asleep.as_ref().expect("asleep");
    let mut c = Compiler::new(heap, first_id);
    c.aliases = a.aliases.clone();
    let mut around = FnCtx { blocks: a.around.clone(), ..FnCtx::default() };
    // With no owner around it there is only the script.
    let owner = a.owner.unwrap_or(Owner { derived: false, fixed: false, fields: false });
    around.f.derived = owner.derived;
    (around.fixed, around.fields) = (owner.fixed, owner.fields);
    c.fns.push(around);
    (c.library, c.next_fixed, c.next_fields) = (func.library, a.fixed, a.fields);
    c.function(&a.f, Body::Stmts(&a.f.body), &func.name, false)
}

type Aliases = std::collections::HashMap<String, (String, Option<String>)>;

impl Func {
    /// The function with its code, if it was put off and called since.
    pub(crate) fn awake(self: &Rc<Func>) -> &Rc<Func> {
        self.asleep.as_ref().and_then(|a| a.awake.get()).unwrap_or(self)
    }

    /// The source line of the instruction at byte `pc`.
    pub fn line_at(&self, pc: usize) -> u32 {
        let i = self.lines.partition_point(|&(at, _)| at as usize <= pc);
        if i == 0 { self.line } else { self.lines[i - 1].1 }
    }
    /// Has every feedback slot seen a value (has all the code run)?
    #[cold]
    pub(crate) fn slots_seen(&self) -> bool {
        self.slots.iter().all(|s| s.colors.get()[0] != 0)
    }
}

type R<T> = Result<T, SyntaxError>;

/// Compiles a whole script. Function ids start at `first_id`.
pub(crate) fn compile(heap: &mut Heap, script: &[Stmt], first_id: u32) -> R<Rc<Func>> {
    compile_shared(heap, script, first_id, false)
}

/// The same for one script of several. With `shared` the others see the
/// `let`s, `const`s and classes it declares outside of blocks.
pub(crate) fn compile_shared(
    heap: &mut Heap,
    script: &[Stmt],
    first_id: u32,
    shared: bool,
) -> R<Rc<Func>> {
    let mut c = Compiler::new(heap, first_id);
    c.shared = shared;
    let main = Function { line: 1, ..Function::default() };
    c.function(&main, Body::Stmts(script), "script", true)
}

/// Compiles one function, as `new Function` makes them.
pub(crate) fn compile_function(
    heap: &mut Heap,
    f: &Function,
    first_id: u32,
    library: bool,
) -> R<Rc<Func>> {
    let name = f.name.clone().unwrap_or_default();
    let mut c = Compiler::new(heap, first_id);
    c.library = library;
    c.function(f, Body::Stmts(&f.body), &name, false)
}

/// Compiles a module, which is an async function (see [`Module`]).
pub(crate) fn compile_module(heap: &mut Heap, m: &Module, first_id: u32) -> R<Rc<Func>> {
    let mut c = Compiler::new(heap, first_id);
    let mut aliases = Aliases::default();
    for (local, n, there) in &m.imports {
        aliases.insert(local.clone(), (format!("%m{n}"), there.clone()));
    }
    c.aliases = Rc::new(aliases);
    c.function(&m.function, Body::Stmts(&m.function.body), "module", false)
}

/// What a function runs: statements, or the fields of a class.
#[derive(Clone, Copy)]
enum Body<'a> {
    Stmts(&'a [Stmt]),
    /// Each with the hidden variable that has its name, if that was computed.
    Fields(&'a [(&'a Member, Option<String>)]),
}

// ----- walking the tree for names -----

/// What the walkers report: a name the code mentions, or a number literal.
#[derive(Clone, Copy)]
enum Seen<'a> {
    Name(&'a str),
    Num(f64),
    /// All the names an inner function mentions, by [`print_of`].
    Inner(&'a [u64]),
}

/// A name as a number. Two names with the same one would only make the
/// compiler keep a variable in a scope for nothing.
fn print_of(name: &str) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    name.hash(&mut h);
    h.finish()
}

impl Seen<'_> {
    /// Whether it is the name with this print, or has it inside.
    fn has(&self, print: u64) -> bool {
        match self {
            Seen::Name(n) => print_of(n) == print,
            Seen::Num(_) => false,
            Seen::Inner(all) => all.binary_search(&print).is_ok(),
        }
    }
}

/// Every name the parameters and the body of a function mention, however
/// deep, by [`print_of`] and in order. It is worked out once: the functions
/// around it are compiled one after the other, and each asks for it.
fn names_in(func: &Function) -> &[u64] {
    func.names.get_or_init(|| {
        let mut all: Vec<u64> = func.params.iter().map(|p| print_of(p)).collect();
        walk_stmts(&func.body, 0, &mut |seen, _| match seen {
            Seen::Name(n) => all.push(print_of(n)),
            Seen::Inner(more) => all.extend(more),
            Seen::Num(_) => {}
        });
        all.sort_unstable();
        all.dedup();
        all.into()
    })
}

/// Works out ahead of time what compiling a script asks of its functions.
pub(crate) fn note_names(script: &[Stmt]) {
    walk_stmts(script, 0, &mut |_, _| {});
}

/// Calls `f(seen, depth)` for every name and number literal in the code;
/// `depth` counts how many functions deep it is.
fn walk_stmts(ss: &[Stmt], d: u32, f: &mut dyn FnMut(Seen, u32)) {
    for s in ss {
        walk_stmt(s, d, f);
    }
}

fn walk_fn(func: &Function, d: u32, f: &mut dyn FnMut(Seen, u32)) {
    if let Some(n) = &func.name {
        f(Seen::Name(n), d);
    }
    f(Seen::Inner(names_in(func)), d + 1);
}

fn walk_stmt(s: &Stmt, d: u32, f: &mut dyn FnMut(Seen, u32)) {
    let e = |x: &Expr, f: &mut dyn FnMut(Seen, u32)| walk_expr(x, d, f);
    match &s.kind {
        S::Expr(x) | S::Throw(x) | S::Return(Some(x)) => e(x, f),
        S::Decl(_, list) => {
            for (target, init) in list {
                walk_pattern(target, d, f);
                if let Some(x) = init {
                    e(x, f);
                }
            }
        }
        S::Class(c) => walk_class(c, d, f),
        S::ForEach { kind, target, value, body, .. } => {
            match kind {
                Some(_) => walk_pattern(target, d, f),
                None => e(target, f),
            }
            e(value, f);
            walk_stmt(body, d, f);
        }
        S::Func(func) => walk_fn(func, d, f),
        S::If(c, a, b) => {
            e(c, f);
            walk_stmt(a, d, f);
            if let Some(b) = b {
                walk_stmt(b, d, f);
            }
        }
        S::Block(b) => walk_stmts(b, d, f),
        // Every name in it may be one of the object's.
        S::With(object, b) => walk_stmt(b, d, &mut |seen, d| {
            if !matches!(seen, Seen::Num(_)) {
                f(Seen::Name(object), d);
            }
            f(seen, d);
        }),
        S::While(c, b) | S::DoWhile(b, c) => {
            e(c, f);
            walk_stmt(b, d, f);
        }
        S::For { init, test, update, body } => {
            if let Some(i) = init {
                walk_stmt(i, d, f);
            }
            for x in [test, update].into_iter().flatten() {
                e(x, f);
            }
            walk_stmt(body, d, f);
        }
        S::Try { block, param, catch, finally } => {
            walk_stmts(block, d, f);
            if let Some(p) = param {
                walk_pattern(p, d, f);
            }
            for b in [catch, finally].into_iter().flatten() {
                walk_stmts(b, d, f);
            }
        }
        S::Switch(x, cases, body) => {
            e(x, f);
            cases.iter().filter_map(|(t, _)| t.as_ref()).for_each(|t| e(t, f));
            walk_stmts(body, d, f);
        }
        S::Labeled(_, b) => walk_stmt(b, d, f),
        S::Return(None) | S::Break(_) | S::Continue(_) | S::Empty => {}
    }
}

/// The names used in a pattern that declares: not those it declares.
fn walk_pattern(x: &Expr, d: u32, f: &mut dyn FnMut(Seen, u32)) {
    match &x.kind {
        E::Array(items) => items.iter().flatten().for_each(|x| walk_pattern(x, d, f)),
        E::Object(props) => {
            for p in props {
                match p {
                    Prop::Value(k, v) => {
                        if let Key::Computed(k) = k {
                            walk_expr(k, d, f);
                        }
                        walk_pattern(v, d, f);
                    }
                    Prop::Spread(v) => walk_pattern(v, d, f),
                    _ => {}
                }
            }
        }
        E::Spread(t) => walk_pattern(t, d, f),
        E::Assign(_, t, value) => {
            walk_pattern(t, d, f);
            walk_expr(value, d, f);
        }
        _ => {}
    }
}

fn walk_class(c: &Class, d: u32, f: &mut dyn FnMut(Seen, u32)) {
    if let Some(p) = &c.parent {
        walk_expr(p, d, f);
    }
    walk_fn(&c.constructor, d, f);
    for m in &c.members {
        if let Key::Computed(k) = &m.key {
            walk_expr(k, d, f);
        }
        match &m.what {
            Part::Field(None) => {}
            // Fields are worked out in a function of their own.
            Part::Field(Some(x)) => walk_expr(x, d + 1, f),
            Part::Method(x) | Part::Getter(x) | Part::Setter(x) => walk_expr(x, d, f),
            Part::Block(x) => walk_expr(x, d + 1, f),
        }
    }
}

fn walk_expr(x: &Expr, d: u32, f: &mut dyn FnMut(Seen, u32)) {
    let w = |x: &Expr, f: &mut dyn FnMut(Seen, u32)| walk_expr(x, d, f);
    match &x.kind {
        E::Ident(n) => f(Seen::Name(n), d),
        E::Func(func) => walk_fn(func, d, f),
        E::Template(_, es) | E::Seq(es) => es.iter().for_each(|e| w(e, f)),
        E::Array(es) => es.iter().flatten().for_each(|e| w(e, f)),
        E::Object(ps) => {
            for p in ps {
                match p {
                    Prop::Value(k, v) | Prop::Getter(k, v) | Prop::Setter(k, v) => {
                        if let Key::Computed(k) = k {
                            w(k, f);
                        }
                        w(v, f);
                    }
                    Prop::Spread(v) => w(v, f),
                }
            }
        }
        E::Class(c) => walk_class(c, d, f),
        E::Tagged(t, _, es) => {
            w(t, f);
            es.iter().for_each(|e| w(e, f));
        }
        E::Default(a, b) => {
            w(a, f);
            w(b, f);
        }
        E::Private(a, n) | E::HasPrivate(n, a) => {
            f(Seen::Name(&format!("#{n}")), d);
            w(a, f);
        }
        E::Super(k) => {
            for n in ["%home", "%class", "%this"] {
                f(Seen::Name(n), d);
            }
            if let Key::Computed(k) = &**k {
                w(k, f);
            }
        }
        E::SuperCall(args) => {
            for n in ["%class", "%fields", "%this", "%new"] {
                f(Seen::Name(n), d);
            }
            args.iter().for_each(|e| w(e, f));
        }
        E::Spread(a) | E::Chain(a) | E::Link(a) | E::Delete(a) | E::Await(a) => w(a, f),
        E::Import(a) => {
            f(Seen::Name("%meta"), d);
            w(a, f);
        }
        E::Yield(a, _) => {
            if let Some(a) = a {
                w(a, f);
            }
        }
        E::Unary(_, a) | E::Member(a, _) | E::Update { target: a, .. } => w(a, f),
        E::Binary(_, a, b) | E::Logical(_, a, b) | E::Assign(_, a, b) | E::Index(a, b) => {
            // A number read as an operand (`n - 1`, `a[0]`, `s += 2`) is
            // reported; one only stored (`x = 0`) is not.
            if matches!(x.kind, E::Binary(..) | E::Index(..) | E::Assign(AssignOp::Op(_), ..)) {
                for side in [a, b] {
                    if let E::Num(n) = side.kind {
                        f(Seen::Num(n), d);
                    }
                }
            }
            w(a, f);
            w(b, f);
        }
        E::Cond(a, b, c) => [a, b, c].into_iter().for_each(|e| w(e, f)),
        E::Call(g, args) | E::New(g, args) => {
            w(g, f);
            args.iter().for_each(|e| w(e, f));
        }
        E::Num(_) | E::Str(_) | E::Bool(_) | E::Null | E::This => {}
        E::Big(_) | E::Regex(..) | E::Rest(_) => {}
    }
}

/// True when compiling `x` into a register writes that register only at
/// the very end, after every part of `x` has been read.
fn writes_last(x: &Expr) -> bool {
    matches!(
        x.kind,
        E::Num(_)
            | E::Str(_)
            | E::Bool(_)
            | E::Null
            | E::Binary(..)
            | E::Unary(..)
            | E::Member(..)
            | E::Index(..)
            | E::Call(..)
            | E::New(..)
    )
}

fn mentions(x: &Expr, name: &str) -> bool {
    let mut found = false;
    walk_expr(x, 0, &mut |n, _| found |= matches!(n, Seen::Name(n) if n == name));
    found
}

/// The `var` names declared in a function body (not in inner functions).
fn collect_vars(ss: &[Stmt], out: &mut Vec<String>) {
    walk_vars(ss, None, out);
}

/// Functions declared inside blocks. An old sloppy-mode rule (Annex B of
/// the spec) also makes each one a `var` of the enclosing function, so
/// code after the block can still call it.
fn block_funcs(ss: &[Stmt]) -> Vec<String> {
    let mut out = Vec::new();
    walk_vars(ss, Some(false), &mut out);
    out
}

/// Finds `var` names, or with `funcs` set, nested function names
/// (`Some(true)` once inside a block).
fn walk_vars(ss: &[Stmt], funcs: Option<bool>, out: &mut Vec<String>) {
    let inner = funcs.map(|_| true);
    let collect_vars = |ss: &[Stmt], out: &mut Vec<String>| walk_vars(ss, inner, out);
    for s in ss {
        match &s.kind {
            S::Decl(DeclKind::Var, list) if funcs.is_none() => {
                list.iter().for_each(|(t, _)| pattern_names(t, out))
            }
            S::ForEach { kind, target, body, .. } => {
                if *kind == Some(DeclKind::Var) && funcs.is_none() {
                    pattern_names(target, out);
                }
                collect_vars(std::slice::from_ref(body), out);
            }
            S::Func(f) if funcs == Some(true) && f.kind == FnKind::Plain => {
                out.push(f.name.clone().expect("named"))
            }
            S::If(_, a, b) => {
                collect_vars(std::slice::from_ref(a), out);
                if let Some(b) = b {
                    collect_vars(std::slice::from_ref(b), out);
                }
            }
            S::Block(b) => collect_vars(b, out),
            S::While(_, b) | S::DoWhile(b, _) | S::Labeled(_, b) | S::With(_, b) => {
                collect_vars(std::slice::from_ref(b), out)
            }
            S::For { init, body, .. } => {
                if let Some(i) = init {
                    collect_vars(std::slice::from_ref(i), out);
                }
                collect_vars(std::slice::from_ref(body), out);
            }
            S::Try { block, catch, finally, .. } => {
                for b in [Some(block), catch.as_ref(), finally.as_ref()].into_iter().flatten() {
                    collect_vars(b, out);
                }
            }
            S::Switch(_, _, b) => collect_vars(b, out),
            _ => {}
        }
    }
}

/// The names a block declares itself: `let`, `const` and functions.
fn lexical(ss: &[Stmt]) -> Vec<(String, DeclKind)> {
    let mut out = Vec::new();
    for s in ss {
        match &s.kind {
            S::Decl(k @ (DeclKind::Let | DeclKind::Const), list) => {
                out.extend(declared(list).into_iter().map(|n| (n, *k)))
            }
            S::Class(c) => out.push((c.name.clone().expect("named"), DeclKind::Let)),
            S::Func(f) => out.push((f.name.clone().expect("named"), DeclKind::Var)),
            _ => {}
        }
    }
    out
}

/// The names the parts of a declaration set.
fn declared(list: &[(Expr, Option<Expr>)]) -> Vec<String> {
    let mut out = Vec::new();
    list.iter().for_each(|(t, _)| pattern_names(t, &mut out));
    out
}

/// Lexical names that the block may read before their declaration runs,
/// so their registers must start out "not set".
fn read_early(ss: &[Stmt], names: &[(String, DeclKind)]) -> HashSet<String> {
    let mut early = HashSet::new();
    let lexical = names.iter().filter(|(_, k)| *k != DeclKind::Var);
    // Those not declared yet at the statement being looked at.
    let mut open: HashSet<&str> = lexical.map(|(n, _)| n.as_str()).collect();
    for s in ss {
        if open.is_empty() {
            break;
        }
        walk_stmt(s, 0, &mut |n, _| {
            if let Seen::Name(n) = n
                && open.contains(n)
                && !early.contains(n)
            {
                early.insert(n.to_string());
            }
        });
        if let S::Decl(_, list) = &s.kind {
            for n in declared(list) {
                open.remove(n.as_str());
            }
        }
        if let S::Class(c) = &s.kind
            && let Some(n) = &c.name
        {
            open.remove(n.as_str());
        }
    }
    early
}

fn syntax<T>(message: impl Into<String>, line: u32) -> R<T> {
    Err(SyntaxError { message: message.into(), line, col: 1 })
}

// ----- the compiler -----

#[derive(Clone, Copy, PartialEq)]
enum Loc {
    Reg(u8),
    Slot(u16),
}

struct Binding {
    name: String,
    loc: Loc,
    kind: DeclKind,
    declared: Cell<bool>,
}

/// The variables of a block. Many of them get an index by name: a bundled
/// program can have thousands in one.
#[derive(Default)]
struct Bindings {
    list: Vec<Binding>,
    index: FxMap<String, u32>,
}

/// How many variables are still searched one by one.
const FEW: usize = 8;

impl Bindings {
    fn push(&mut self, b: Binding) {
        if self.list.len() == FEW {
            let names = self.list.iter().zip(0..).map(|(b, i)| (b.name.clone(), i));
            self.index = names.collect();
        }
        if self.list.len() >= FEW {
            self.index.insert(b.name.clone(), self.list.len() as u32);
        }
        self.list.push(b);
    }

    /// Where the newest one called `name` is.
    fn at(&self, name: &str) -> Option<usize> {
        match self.list.len() > FEW {
            true => self.index.get(name).map(|&i| i as usize),
            false => self.list.iter().rposition(|b| b.name == name),
        }
    }
}

impl FromIterator<Binding> for Bindings {
    fn from_iter<T: IntoIterator<Item = Binding>>(all: T) -> Bindings {
        let mut out = Bindings::default();
        all.into_iter().for_each(|b| out.push(b));
        out
    }
}

struct Block {
    bindings: Bindings,
    /// True if this block has a scope object at run time.
    runtime: bool,
    /// Reads always check for "not set" (used in `switch`).
    always_check: bool,
    /// The first register this block owns.
    mark: u16,
    /// How many `with` statements it is in, itself included.
    withs: u8,
}

/// Where a `break` or `continue` can go.
struct JumpCtx {
    labels: Vec<String>,
    is_loop: bool,
    /// Plain `break` (no label) stops here: loops and `switch`.
    plain_break: bool,
    breaks: Vec<usize>,
    continues: Vec<usize>,
    scopes: usize,
    finallys: usize,
    /// The same for `continue`: a `for-of` loop puts its turns in one.
    turn_finallys: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Exit {
    Break(usize),
    Continue(usize),
    Return,
}

/// A `finally` block that `break`, `continue` and `return` must pass through.
struct FinallyCtx {
    kind: u8,
    val: u8,
    exits: Vec<Exit>,
    entries: Vec<usize>,
}

/// Where a name lives.
enum Var {
    Reg(u8, bool, DeclKind),
    Slot(u8, u16, bool, DeclKind),
    Global,
    /// Maybe a property of the object in this variable (`with`).
    With(String),
}

#[derive(Default)]
struct FnCtx {
    f: Func,
    /// Feedback slots handed out so far.
    fb_len: usize,
    captured: HashSet<u64>,
    blocks: Vec<Rc<Block>>,
    next_reg: u16,
    max_reg: u16,
    jumps: Vec<JumpCtx>,
    finallys: Vec<FinallyCtx>,
    pending_labels: Vec<String>,
    /// Block functions that are also `var`s here (see [`block_funcs`]).
    annex: Vec<String>,
    atom_idx: FxMap<Atom, u16>,
    num_idx: FxMap<u64, u16>,
    last_line: u32,
    /// The jumps out of each `a?.b` being compiled.
    chains: Vec<Vec<usize>>,
    /// A static member of a class: its `super` is the class's parent.
    fixed: bool,
    /// The class it constructs has fields.
    fields: bool,
}

struct Compiler<'h> {
    heap: &'h mut Heap,
    fns: Vec<FnCtx>,
    next_id: u32,
    /// Names a module imports: the variable that has the other module, and
    /// what the name is called there.
    aliases: Rc<Aliases>,
    /// How many `with` objects around a name were already looked in.
    past: u8,
    /// It compiles the engine's own functions.
    library: bool,
    /// It compiles a script that others follow (see [`compile_shared`]).
    shared: bool,
    /// What the next function compiled is (see [`FnCtx`]).
    next_fixed: bool,
    next_fields: bool,
}

/// Variables get registers while fewer than this are taken. The rest live
/// in a scope object, as an instruction can name only 256 registers.
const VAR_REGS: u16 = 140;

impl<'h> Compiler<'h> {
    fn new(heap: &'h mut Heap, next_id: u32) -> Compiler<'h> {
        Compiler {
            heap,
            fns: Vec::new(),
            next_id,
            aliases: Default::default(),
            past: 0,
            library: false,
            shared: false,
            next_fixed: false,
            next_fields: false,
        }
    }

    fn c(&mut self) -> &mut FnCtx {
        self.fns.last_mut().expect("function")
    }

    /// Reports `name` declared twice, at the line of its last declaration.
    fn redeclared<T>(&self, stmts: &[Stmt], name: &str) -> R<T> {
        let line = stmts
            .iter()
            .rev()
            .find(|s| match &s.kind {
                S::Decl(_, list) => declared(list).iter().any(|n| n == name),
                S::Func(f) => f.name.as_deref() == Some(name),
                _ => false,
            })
            .map(|s| s.line);
        syntax(format!("'{name}' has already been declared"), line.unwrap_or(1))
    }

    fn err<T>(&self, msg: &str) -> R<T> {
        syntax(msg, self.fns.last().map_or(1, |f| f.last_line))
    }

    // ----- emitting code -----

    fn pc(&mut self) -> usize {
        self.c().f.code.len()
    }

    fn line(&mut self, line: u32) {
        let c = self.c();
        if line != c.last_line {
            c.last_line = line;
            let at = c.f.code.len() as u32;
            c.f.lines.push((at, line));
        }
    }

    /// Writes one instruction. `args` gives every operand except the
    /// feedback slot, which is added here. Returns the instruction's start.
    fn emit(&mut self, op: Op, args: &[i64]) -> usize {
        let c = self.c();
        let at = c.f.code.len();
        c.f.code.push(op as u8);
        let mut a = args.iter();
        for kind in TABLE[op as usize].operands {
            let code = &mut c.f.code;
            match kind {
                Operand::Fb => {
                    code.extend_from_slice(&(c.fb_len as u16).to_le_bytes());
                    // A huge function's later instructions share the last
                    // slot, which keeps nothing: see `NO_SLOT`.
                    c.fb_len = (c.fb_len + 1).min(NO_SLOT);
                }
                Operand::Reg | Operand::Count => code.push(*a.next().expect("operand") as u8),
                Operand::Small => code.push(*a.next().expect("operand") as i8 as u8),
                Operand::Idx | Operand::Wide => {
                    code.extend_from_slice(&(*a.next().expect("operand") as u16).to_le_bytes())
                }
                Operand::Jmp => {
                    code.extend_from_slice(&(*a.next().expect("operand") as i32).to_le_bytes())
                }
            }
        }
        at
    }

    /// Writes a jump whose target is filled in later by [`Self::patch`].
    fn jump(&mut self, op: Op, args: &[i64]) -> usize {
        let mut a = args.to_vec();
        a.push(0);
        self.emit(op, &a)
    }

    /// Points the jump at `at` to `target`.
    fn patch_to(&mut self, at: usize, target: usize) {
        let size: usize = 1 + TABLE[self.c().f.code[at] as usize]
            .operands
            .iter()
            .map(|o| o.size())
            .sum::<usize>();
        let off = (target as i64 - at as i64) as i32;
        self.c().f.code[at + size - 4..at + size].copy_from_slice(&off.to_le_bytes());
    }

    fn patch(&mut self, at: usize) {
        let here = self.pc();
        self.patch_to(at, here);
    }

    fn jump_back(&mut self, op: Op, args: &[i64], target: usize) {
        let at = self.jump(op, args);
        self.patch_to(at, target);
    }

    fn atom(&mut self, text: &[u16]) -> R<i64> {
        let a = self.heap.atom16(text);
        let c = self.c();
        if let Some(&i) = c.atom_idx.get(&a) {
            return Ok(i as i64);
        }
        let i = c.f.atoms.len();
        if i > u16::MAX as usize {
            return self.err("too many names in one function");
        }
        let c = self.c();
        c.f.atoms.push(a);
        c.atom_idx.insert(a, i as u16);
        Ok(i as i64)
    }

    fn name(&mut self, s: &str) -> R<i64> {
        let units: Vec<u16> = s.encode_utf16().collect();
        self.atom(&units)
    }

    fn load_num(&mut self, d: u8, n: f64) -> R<()> {
        if n == n.trunc() && (-128.0..128.0).contains(&n) && !(n == 0.0 && n.is_sign_negative()) {
            self.emit(Op::LoadInt, &[d as i64, n as i64]);
            return Ok(());
        }
        let c = self.c();
        let i = match c.num_idx.get(&n.to_bits()) {
            Some(&i) => i as usize,
            None => {
                let i = c.f.nums.len();
                if i > u16::MAX as usize {
                    return self.err("too many numbers in one function");
                }
                let c = self.c();
                c.f.nums.push(n);
                c.num_idx.insert(n.to_bits(), i as u16);
                i
            }
        };
        self.emit(Op::LoadNum, &[d as i64, i as i64]);
        Ok(())
    }

    fn throw_error(&mut self, kind: usize, msg: &str) -> R<()> {
        let m = self.name(msg)?;
        self.emit(Op::ThrowError, &[kind as i64, m]);
        Ok(())
    }

    // ----- registers -----

    fn alloc(&mut self) -> R<u8> {
        let c = self.c();
        if c.next_reg >= 256 {
            return self.err("this function needs more than 256 registers");
        }
        let r = c.next_reg;
        c.next_reg += 1;
        c.max_reg = c.max_reg.max(c.next_reg);
        Ok(r as u8)
    }

    fn mark(&mut self) -> u16 {
        self.c().next_reg
    }

    fn release(&mut self, m: u16) {
        self.c().next_reg = m;
    }

    fn target(&mut self, dst: Option<u8>) -> R<u8> {
        match dst {
            Some(d) => Ok(d),
            None => self.alloc(),
        }
    }

    // ----- functions and blocks -----

    fn function(&mut self, f: &Function, run: Body, name: &str, script: bool) -> R<Rc<Func>> {
        let id = self.next_id;
        self.next_id += 1;
        let (fixed, fields) =
            (std::mem::take(&mut self.next_fixed), std::mem::take(&mut self.next_fields));
        let body = match run {
            Body::Stmts(b) => b,
            Body::Fields(_) => &[],
        };
        let mut captured = HashSet::new();
        let mut consts: Vec<f64> = Vec::new();
        let room = MAX_CONSTS.min(200usize.saturating_sub(f.params.len()));
        let mut seen = |n: Seen, d: u32| match n {
            Seen::Name(n) if d > 0 => {
                captured.insert(print_of(n));
            }
            Seen::Inner(all) => captured.extend(all),
            // Number literals of this function (up to MAX_CONSTS) get
            // registers filled when a call starts, so using one costs no
            // instruction.
            Seen::Num(x)
                if d == 0
                    && consts.len() < room
                    && !consts.iter().any(|c| c.to_bits() == x.to_bits()) =>
            {
                consts.push(x);
            }
            _ => {}
        };
        walk_stmts(body, 0, &mut seen);
        if let Body::Fields(list) = run {
            for (m, _) in list {
                if let Part::Field(Some(x)) | Part::Block(x) = &m.what {
                    walk_expr(x, 0, &mut seen);
                }
            }
        }
        if self.fns.is_empty() && !self.aliases.is_empty() {
            captured.extend(f.params.iter().map(|p| print_of(p)));
        }
        if f.params.len() > 200 {
            return syntax("too many parameters", f.line);
        }
        let (params, arrow, line) = (f.params.len() as u8, f.arrow, f.line);
        let mut regs = params as u16 + consts.len() as u16;
        let takes = f.args && (f.rest || !f.arrow);
        let args = takes.then(|| {
            regs += 1;
            (regs - 1) as u8
        });
        let func = Func {
            id,
            name: name.into(),
            line,
            params,
            arrow,
            library: self.library,
            text: f.text.clone().filter(|_| !self.library),
            kind: f.kind,
            strict: f.strict,
            method: f.method || f.arrow || f.kind != FnKind::Plain,
            class: f.class,
            derived: f.derived,
            length: f.length,
            args,
            consts: consts.iter().map(|&n| Value::num(n)).collect(),
            warm: Cell::new(WARM_UP),
            ..Func::default()
        };
        self.fns.push(FnCtx {
            f: func,
            captured,
            next_reg: regs,
            max_reg: regs,
            fixed,
            fields,
            ..FnCtx::default()
        });
        self.line(f.line);
        let mut vars = Vec::new();
        collect_vars(body, &mut vars);
        let lex = lexical(body);
        let lexical_: HashSet<&str> =
            (lex.iter()).filter(|(_, k)| *k != DeclKind::Var).map(|(n, _)| n.as_str()).collect();
        let annex: Vec<String> = block_funcs(body)
            .into_iter()
            .filter(|n| !f.params.contains(n) && !lexical_.contains(n.as_str()))
            .collect();
        vars.extend(annex.iter().cloned());
        self.c().annex = annex;
        if script {
            for v in
                vars.iter().chain(lex.iter().filter(|(_, k)| *k == DeclKind::Var).map(|(n, _)| n))
            {
                let a = self.name(v)?;
                self.emit(Op::DefGlobal, &[a]);
            }
            let lex: Vec<_> = lex.into_iter().filter(|(_, k)| *k != DeclKind::Var).collect();
            let shared = match self.shared {
                true => lex.clone(),
                false => Vec::new(),
            };
            // They live in a scope, where the other scripts find them.
            self.c().captured.extend(shared.iter().map(|(n, _)| print_of(n)));
            self.enter_block(body, lex, Vec::new(), false)?;
            for (n, kind) in shared {
                let Var::Slot(_, slot, ..) = self.resolve(&n) else { continue };
                let a = self.name(&n)?;
                self.emit(Op::Share, &[a, slot as i64, (kind == DeclKind::Const) as i64]);
            }
        } else {
            let known: HashSet<&str> = vars.iter().chain(&f.params).map(String::as_str).collect();
            if let Some((n, _)) =
                lex.iter().find(|(n, k)| *k != DeclKind::Var && known.contains(n.as_str()))
            {
                return self.redeclared(body, n);
            }
            // Parameters, then `var`s, then the body's own declarations.
            // With a repeated parameter name, the last one wins.
            let mut seen = HashSet::new();
            let mut params: Vec<(String, u8)> = f
                .params
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, p)| seen.insert(p.as_str()))
                .map(|(i, p)| (p.clone(), i as u8))
                .collect();
            params.reverse();
            let own = f.params.iter().any(|p| p == "arguments")
                || lex.iter().any(|(n, _)| n == "arguments");
            if let (Some(r), false) = (args.filter(|_| !f.arrow), own) {
                params.push(("arguments".into(), r));
                vars.retain(|v| v != "arguments");
            }
            if f.new_target && !f.arrow {
                vars.push("%new".into());
            }
            let this = f.derived.then(|| ("%this".to_owned(), DeclKind::Let));
            let taken: HashSet<&str> = lex.iter().map(|(n, _)| n.as_str()).collect();
            vars.retain(|v| !f.params.contains(v) && !taken.contains(v.as_str()));
            vars.sort();
            vars.dedup();
            let vars = vars.into_iter().map(|v| (v, DeclKind::Var));
            self.enter_block(body, vars.chain(this).chain(lex).collect(), params, false)?;
            if f.new_target && !f.arrow {
                let r = self.alloc()?;
                self.emit(Op::NewTarget, &[r as i64]);
                self.store_var("%new", r, true)?;
            }
            if fields && !f.derived {
                self.run_fields()?;
            }
        }
        if f.kind != FnKind::Plain {
            self.emit(Op::Begin, &[]);
        }
        // A script gives back the value of its last statement when that
        // statement is an expression, like `a.length` at the end.
        let (last, rest) = match body.split_last() {
            Some((s @ Stmt { kind: S::Expr(e), .. }, rest)) if script => (Some((s, e)), rest),
            _ => (None, body),
        };
        self.c().f.vars_end = self.c().next_reg;
        // A generator stops here first, after its parameters are set.
        let mut rest = rest;
        if matches!(f.kind, FnKind::Generator | FnKind::AsyncGenerator) {
            let set_up = |s: &&Stmt| {
                matches!(&s.kind, S::Decl(DeclKind::Var, l) if matches!(
                    &l[0].1, Some(Expr { kind: E::Default(..) | E::Rest(_), .. })))
                    || matches!(&s.kind, S::Decl(DeclKind::Var, l) if matches!(
                        &l[0].1, Some(Expr { kind: E::Ident(n), .. }) if n.starts_with('%')))
            };
            let n = rest.iter().take_while(set_up).count();
            self.stmts(&rest[..n])?;
            rest = &rest[n..];
            self.emit(Op::Pause, &[]);
        }
        self.stmts(rest)?;
        if let Body::Fields(list) = run {
            self.set_fields(list)?;
        }
        let r = self.alloc()?;
        if last.is_none() && f.derived {
            self.this(Some(r))?;
        }
        match last {
            Some((s, e)) => {
                self.line(s.line);
                self.expr(e, Some(r))?;
            }
            None if f.derived => {}
            None => {
                self.emit(Op::LoadUndef, &[r as i64]);
            }
        }
        self.emit(Op::Ret, &[r as i64]);
        let mut c = self.fns.pop().expect("function");
        c.f.regs = c.max_reg;
        c.f.slots =
            (0..c.fb_len + usize::from(c.fb_len == NO_SLOT)).map(|_| Slot::default()).collect();
        c.f.globals = c.f.atoms.iter().map(|_| Cell::new(u32::MAX)).collect();
        c.f.code.extend([0; WINDOW]);
        crate::ops::check(&c.f);
        Ok(Rc::new(c.f))
    }

    /// Opens a block that declares `names`. `params` are names already in
    /// registers (function parameters, or a `catch` value).
    fn enter_block(
        &mut self,
        stmts: &[Stmt],
        names: Vec<(String, DeclKind)>,
        params: Vec<(String, u8)>,
        always_check: bool,
    ) -> R<()> {
        let mut seen = HashSet::new();
        let mut vars = Vec::new();
        collect_vars(stmts, &mut vars);
        let vars: HashSet<String> = vars.into_iter().collect();
        for (n, k) in &names {
            if *k != DeclKind::Var && (!seen.insert(n.as_str()) || vars.contains(n)) {
                return self.redeclared(stmts, n);
            }
        }
        let early = read_early(stmts, &names);
        let mark = self.mark();
        let withs = self.withs() + names.iter().any(|(n, _)| n.starts_with("%with")) as u8;
        let mut block =
            Block { bindings: Bindings::default(), runtime: false, always_check, mark, withs };
        let mut slots = 0u16;
        let mut copies = Vec::new();
        let all = params
            .iter()
            .map(|(n, r)| (n.clone(), DeclKind::Var, Some(*r)))
            .chain(names.into_iter().map(|(n, k)| (n, k, None)));
        for (name, kind, reg) in all {
            let full = reg.is_none() && self.c().next_reg >= VAR_REGS;
            let loc = if full || self.c().captured.contains(&print_of(&name)) {
                if slots == u16::MAX {
                    return self.err("too many captured variables in one block");
                }
                slots += 1;
                copies.push((reg, slots - 1, kind));
                Loc::Slot(slots - 1)
            } else {
                Loc::Reg(match reg {
                    Some(r) => r,
                    None => self.alloc()?,
                })
            };
            if let (Loc::Reg(r), DeclKind::Let | DeclKind::Const) = (loc, kind)
                && (early.contains(&name) || always_check || name.starts_with('%'))
            {
                self.emit(Op::LoadHole, &[r as i64]);
            }
            block.bindings.push(Binding { name, loc, kind, declared: Cell::new(false) });
        }
        if slots > 0 {
            self.emit(Op::PushScope, &[slots as i64]);
            block.runtime = true;
            let m = self.mark();
            let mut unset = None;
            for (reg, slot, kind) in copies {
                // Parameters and `var`s start with a value; `let`s stay "not set".
                if kind == DeclKind::Var {
                    let r = match reg.or(unset) {
                        Some(r) => r,
                        None => {
                            // One register does for all of them.
                            let t = self.alloc()?;
                            self.emit(Op::LoadUndef, &[t as i64]);
                            *unset.insert(t)
                        }
                    };
                    self.emit(Op::SetSlot, &[r as i64, 0, slot as i64]);
                }
            }
            self.release(m);
        }
        self.c().blocks.push(Rc::new(block));
        // Function declarations are ready before the block's first statement.
        for s in stmts {
            if let S::Func(f) = &s.kind {
                let name = f.name.clone().expect("named");
                let m = self.mark();
                let r = self.closure(f, &name, false, None)?;
                self.store_var(&name, r, true)?;
                self.release(m);
            }
        }
        Ok(())
    }

    fn exit_block(&mut self) {
        let b = self.c().blocks.pop().expect("block");
        if b.runtime {
            self.emit(Op::PopScope, &[]);
        }
        self.release(b.mark);
    }

    fn runtime_scopes(&mut self) -> usize {
        self.c().blocks.iter().filter(|b| b.runtime).count()
    }

    /// Compiles an inner function and makes a closure for it.
    fn closure(&mut self, f: &Arc<Function>, hint: &str, is_expr: bool, dst: Option<u8>) -> R<u8> {
        let name = f.name.clone().unwrap_or_else(|| hint.to_string());
        // A named function expression can call itself by name: the name
        // lives in a small scope of its own around the closure.
        let self_scope = is_expr && !f.class && f.name.is_some() && !f.params.contains(&name) && {
            let print = print_of(&name);
            names_in(f).binary_search(&print).is_ok()
        };
        if self_scope {
            let mark = self.mark();
            self.emit(Op::PushScope, &[1]);
            let mut bindings = Bindings::default();
            bindings.push(Binding {
                name: name.clone(),
                loc: Loc::Slot(0),
                kind: DeclKind::Var,
                declared: Cell::new(true),
            });
            let withs = self.withs();
            self.c().blocks.push(Rc::new(Block {
                withs,
                bindings,
                runtime: true,
                always_check: false,
                mark,
            }));
        }
        let func = match self.heap.lazy {
            true => self.put_off(f, &name),
            false => self.function(f, Body::Stmts(&f.body), &name, false)?,
        };
        let c = self.c();
        let k = c.f.funcs.len();
        if k > u16::MAX as usize {
            return self.err("too many functions in one function");
        }
        let c = self.c();
        c.f.funcs.push(func);
        let d = self.target(dst)?;
        self.emit(Op::Closure, &[d as i64, k as i64]);
        if self_scope {
            self.emit(Op::SetSlot, &[d as i64, 0, 0]);
            self.c().blocks.pop();
            self.emit(Op::PopScope, &[]);
        }
        Ok(d)
    }

    /// A stand-in for a function, to be compiled if it is ever called.
    fn put_off(&mut self, f: &Arc<Function>, name: &str) -> Rc<Func> {
        let id = self.next_id;
        self.next_id += 1;
        let around = self.fns.iter().flat_map(|f| f.blocks.iter().cloned()).collect();
        let owner = self.fns.iter().rev().find(|f| !f.f.arrow);
        let owner = owner.map(|f| Owner { derived: f.f.derived, fixed: f.fixed, fields: f.fields });
        let asleep = Asleep {
            f: f.clone(),
            around,
            owner,
            aliases: self.aliases.clone(),
            fixed: std::mem::take(&mut self.next_fixed),
            fields: std::mem::take(&mut self.next_fields),
            awake: Default::default(),
        };
        Rc::new(Func {
            id,
            name: name.into(),
            line: f.line,
            params: f.params.len() as u8,
            arrow: f.arrow,
            library: self.library,
            text: f.text.clone().filter(|_| !self.library),
            kind: f.kind,
            strict: f.strict,
            method: f.method || f.arrow || f.kind != FnKind::Plain,
            class: f.class,
            derived: f.derived,
            length: f.length,
            warm: Cell::new(WARM_UP),
            asleep: Some(Box::new(asleep)),
            ..Func::default()
        })
    }

    // ----- variables -----

    fn resolve(&mut self, name: &str) -> Var {
        if self.withs() > self.past
            && let Some(object) = self.with_around(name)
        {
            return Var::With(object);
        }
        self.resolve_skip(name, 0)
    }

    /// How many `with` statements are around this place.
    fn withs(&self) -> u8 {
        let mut blocks = self.fns.iter().rev().filter_map(|f| f.blocks.last());
        blocks.next().map_or(0, |b| b.withs)
    }

    /// The nearest `with` object to look for `name` in, unless a variable
    /// comes first.
    fn with_around(&self, name: &str) -> Option<String> {
        if name.starts_with(['%', '#']) {
            return None;
        }
        let mut past = self.past;
        for b in self.fns.iter().rev().flat_map(|f| f.blocks.iter().rev()) {
            if b.bindings.at(name).is_some() {
                return None;
            }
            // Not while the object itself is being worked out.
            let first = b.bindings.list.first().filter(|b| b.declared.get()).map(|b| &b.name);
            if let Some(object) = first.filter(|n| n.starts_with("%with")) {
                if past == 0 {
                    return Some(object.clone());
                }
                past -= 1;
            }
        }
        None
    }

    /// Loads `object` and jumps if it has no property `name`. Gives the
    /// object's register and the jump.
    fn look_in(&mut self, object: &str, name: &str) -> R<(u8, usize)> {
        let o = self.load_var(object, None)?;
        let k = self.alloc()?;
        let a = self.name(name)?;
        self.emit(Op::LoadStr, &[k as i64, a]);
        self.emit(Op::In, &[k as i64, k as i64, o as i64]);
        Ok((o, self.jump(Op::JmpFalse, &[k as i64])))
    }

    /// Reads the name `typeof` is asked about: one that is missing is
    /// undefined.
    fn typeof_with(&mut self, name: &str, d: u8) -> R<()> {
        match self.resolve(name) {
            Var::With(object) => {
                let m = self.mark();
                let (o, missing) = self.look_in(&object, name)?;
                let a = self.name(name)?;
                self.emit(Op::GetProp, &[d as i64, o as i64, a]);
                let end = self.jump(Op::Jmp, &[]);
                self.release(m);
                self.patch(missing);
                self.past += 1;
                let read = self.typeof_with(name, d);
                self.past -= 1;
                read?;
                self.patch(end);
            }
            Var::Global => {
                let a = self.name(name)?;
                self.emit(Op::GetGlobalSoft, &[d as i64, a]);
            }
            _ => drop(self.load_var(name, Some(d))?),
        }
        Ok(())
    }

    /// Reads a name inside `with`. A method called by its name alone gets
    /// the object as its `this`.
    fn load_with(&mut self, object: &str, name: &str, d: u8, this: Option<u8>) -> R<()> {
        let m = self.mark();
        let (o, missing) = self.look_in(object, name)?;
        let a = self.name(name)?;
        self.emit(Op::GetProp, &[d as i64, o as i64, a]);
        if let Some(this) = this {
            self.emit(Op::Mov, &[this as i64, o as i64]);
        }
        let end = self.jump(Op::Jmp, &[]);
        self.release(m);
        self.patch(missing);
        self.past += 1;
        let read = match self.resolve(name) {
            Var::With(next) => self.load_with(&next, name, d, this),
            _ => self.load_var(name, Some(d)).map(drop),
        };
        self.past -= 1;
        read?;
        self.patch(end);
        Ok(())
    }

    /// Finds the variable `name`, passing over the `skip` innermost ones.
    fn resolve_skip(&mut self, name: &str, mut skip: usize) -> Var {
        let mut depth = 0u8;
        let last = self.fns.len() - 1;
        for (fi, f) in self.fns.iter().enumerate().rev() {
            for b in f.blocks.iter().rev() {
                if let Some(at) = b.bindings.at(name) {
                    let bd = &b.bindings.list[at];
                    if skip > 0 {
                        skip -= 1;
                        if b.runtime {
                            depth += 1;
                        }
                        continue;
                    }
                    let lexical = bd.kind != DeclKind::Var;
                    return match bd.loc {
                        Loc::Reg(r) => {
                            Var::Reg(r, lexical && (!bd.declared.get() || b.always_check), bd.kind)
                        }
                        Loc::Slot(i) => Var::Slot(
                            depth,
                            i,
                            lexical && (fi != last || !bd.declared.get() || b.always_check),
                            bd.kind,
                        ),
                    };
                }
                if b.runtime {
                    depth += 1;
                }
            }
        }
        Var::Global
    }

    /// Marks the newest binding called `name` as declared (its `let` ran).
    fn declare(&mut self, name: &str) {
        for b in self.c().blocks.iter().rev() {
            if let Some(at) = b.bindings.at(name) {
                b.bindings.list[at].declared.set(true);
                return;
            }
        }
    }

    fn check_hole(&mut self, r: u8, name: &str) -> R<()> {
        let a = self.name(name)?;
        self.emit(Op::CheckHole, &[r as i64, a]);
        Ok(())
    }

    fn load_var(&mut self, name: &str, dst: Option<u8>) -> R<u8> {
        match self.resolve(name) {
            Var::With(object) => {
                let d = self.target(dst)?;
                self.load_with(&object, name, d, None)?;
                Ok(d)
            }
            Var::Reg(r, check, _) => {
                if check {
                    self.check_hole(r, name)?;
                }
                match dst {
                    Some(d) if d != r => {
                        self.emit(Op::Mov, &[d as i64, r as i64]);
                        Ok(d)
                    }
                    _ => Ok(r),
                }
            }
            Var::Slot(depth, i, check, _) => {
                let d = self.target(dst)?;
                self.emit(Op::GetSlot, &[d as i64, depth as i64, i as i64]);
                if check {
                    self.check_hole(d, name)?;
                }
                Ok(d)
            }
            Var::Global if self.aliases.contains_key(name) => {
                let (from, there) = self.aliases[name].clone();
                let Some(there) = there else { return self.load_var(&from, dst) };
                let d = self.target(dst)?;
                let m = self.mark();
                let o = self.load_var(&from, None)?;
                let a = self.name(&there)?;
                self.emit(Op::GetProp, &[d as i64, o as i64, a]);
                self.release(m);
                Ok(d)
            }
            Var::Global => {
                let d = self.target(dst)?;
                match name {
                    "undefined" => {
                        self.emit(Op::LoadUndef, &[d as i64]);
                    }
                    "NaN" => self.load_num(d, f64::NAN)?,
                    "Infinity" => self.load_num(d, f64::INFINITY)?,
                    _ => {
                        let a = self.name(name)?;
                        self.emit(Op::GetGlobal, &[d as i64, a]);
                    }
                }
                Ok(d)
            }
        }
    }

    /// Stores register `src` into a variable. `init` is true for the
    /// declaration itself, which may set a `const` and needs no check.
    fn store_var(&mut self, name: &str, src: u8, init: bool) -> R<()> {
        let v = if init { self.resolve_skip(name, 0) } else { self.resolve(name) };
        self.store_to(v, name, src, init)?;
        if init {
            self.declare(name);
        }
        Ok(())
    }

    fn store_to(&mut self, v: Var, name: &str, src: u8, init: bool) -> R<()> {
        match v {
            Var::With(object) => {
                let m = self.mark();
                let (o, missing) = self.look_in(&object, name)?;
                let a = self.name(name)?;
                self.emit(Op::SetProp, &[o as i64, a, src as i64]);
                let end = self.jump(Op::Jmp, &[]);
                self.release(m);
                self.patch(missing);
                self.past += 1;
                let next = self.resolve(name);
                let wrote = self.store_to(next, name, src, init);
                self.past -= 1;
                wrote?;
                self.patch(end);
            }
            Var::Reg(r, check, kind) => {
                if !init && check {
                    self.check_hole(r, name)?;
                }
                if !init && kind == DeclKind::Const {
                    return self.throw_error(1, "Assignment to constant variable.");
                }
                if r != src {
                    self.emit(Op::Mov, &[r as i64, src as i64]);
                }
            }
            Var::Slot(depth, i, check, kind) => {
                if !init && check {
                    let m = self.mark();
                    let t = self.alloc()?;
                    self.emit(Op::GetSlot, &[t as i64, depth as i64, i as i64]);
                    self.check_hole(t, name)?;
                    self.release(m);
                }
                if !init && kind == DeclKind::Const {
                    return self.throw_error(1, "Assignment to constant variable.");
                }
                self.emit(Op::SetSlot, &[src as i64, depth as i64, i as i64]);
            }
            Var::Global => {
                let a = self.name(name)?;
                self.emit(Op::SetGlobal, &[src as i64, a]);
            }
        }
        Ok(())
    }

    /// When a block function's declaration runs, it is copied to the
    /// matching `var` of the enclosing function (see [`block_funcs`]).
    fn copy_block_func(&mut self, name: &str) -> R<()> {
        // A `let` of the same name in a block between them stops the copy.
        let ok = self.c().annex.iter().any(|n| n == name)
            && match self.resolve_skip(name, 1) {
                Var::Global | Var::With(_) => true,
                Var::Reg(.., kind) | Var::Slot(.., kind) => kind == DeclKind::Var,
            };
        if ok {
            let m = self.mark();
            let r = self.load_var(name, None)?;
            let outer = self.resolve_skip(name, 1);
            self.store_to(outer, name, r, true)?;
            self.release(m);
        }
        Ok(())
    }

    /// Compiles `value` and stores it in variable `name`. Writes straight
    /// into the variable's register when that is safe.
    fn assign_var(&mut self, name: &str, value: &Expr, dst: Option<u8>, init: bool) -> R<u8> {
        if let Var::Reg(r, check, kind) = self.resolve(name)
            && (init || (!check && kind != DeclKind::Const))
            && (writes_last(value) || !mentions(value, name))
        {
            self.named_expr(value, Some(r), name)?;
            if init {
                self.declare(name);
            }
            return self.copy_to(r, dst);
        }
        let d = self.target(dst)?;
        self.named_expr(value, Some(d), name)?;
        self.store_var(name, d, init)?;
        Ok(d)
    }

    fn copy_to(&mut self, r: u8, dst: Option<u8>) -> R<u8> {
        match dst {
            Some(d) if d != r => {
                self.emit(Op::Mov, &[d as i64, r as i64]);
                Ok(d)
            }
            _ => Ok(r),
        }
    }

    // ----- statements -----

    fn stmts(&mut self, ss: &[Stmt]) -> R<()> {
        ss.iter().try_for_each(|s| self.stmt(s))
    }

    fn block(&mut self, ss: &[Stmt], always_check: bool) -> R<()> {
        let lex = self.block_names(ss)?;
        self.enter_block(ss, lex, Vec::new(), always_check)?;
        self.stmts(ss)?;
        self.exit_block();
        Ok(())
    }

    /// The names a block declares, after checking that none clashes.
    fn block_names(&self, ss: &[Stmt]) -> R<Vec<(String, DeclKind)>> {
        // Inside a block a function is like `let`: it clashes with any other
        // declaration of its name there (but not with another function).
        let lex = lexical(ss);
        let mut vars = Vec::new();
        collect_vars(ss, &mut vars);
        for s in ss {
            if let S::Func(f) = &s.kind {
                let n = f.name.as_deref().expect("named");
                if vars.iter().any(|v| v == n)
                    || lex.iter().any(|(m, k)| m == n && *k != DeclKind::Var)
                {
                    return self.redeclared(ss, n);
                }
            }
        }
        Ok(lex)
    }

    fn cond_jump(&mut self, test: &Expr, if_true: bool) -> R<usize> {
        if let E::Unary(Unary::Not, e) = &test.kind {
            return self.cond_jump(e, !if_true);
        }
        let m = self.mark();
        // A comparison jumps directly, without making a boolean first.
        if let E::Binary(op @ (Bin::Lt | Bin::Le | Bin::Gt | Bin::Ge), a, b) = &test.kind {
            let x = self.operand(a, b.assigns())?;
            let y = self.expr(b, None)?;
            self.release(m);
            let ops = match op {
                Bin::Lt => [Op::JmpNotLt, Op::JmpLt],
                Bin::Le => [Op::JmpNotLe, Op::JmpLe],
                Bin::Gt => [Op::JmpNotGt, Op::JmpGt],
                _ => [Op::JmpNotGe, Op::JmpGe],
            };
            return Ok(self.jump(ops[if_true as usize], &[x as i64, y as i64]));
        }
        let r = self.expr(test, None)?;
        self.release(m);
        Ok(self.jump(if if_true { Op::JmpTrue } else { Op::JmpFalse }, &[r as i64]))
    }

    fn stmt(&mut self, s: &Stmt) -> R<()> {
        self.line(s.line);
        match &s.kind {
            S::Expr(e) => self.effect(e)?,
            S::Decl(kind, list) => {
                for (target, init) in list {
                    let m = self.mark();
                    let E::Ident(name) = &target.kind else {
                        let r = self.expr(init.as_ref().expect("a value"), None)?;
                        self.bind(target, r, *kind != DeclKind::Var)?;
                        self.release(m);
                        continue;
                    };
                    match (init, kind) {
                        (Some(e), DeclKind::Var) => {
                            self.assign_var(name, e, None, false)?;
                        }
                        (Some(e), _) => {
                            self.assign_var(name, e, None, true)?;
                        }
                        (None, DeclKind::Var) => {}
                        (None, _) => {
                            let t = self.alloc()?;
                            self.emit(Op::LoadUndef, &[t as i64]);
                            self.store_var(name, t, true)?;
                        }
                    }
                    self.release(m);
                }
            }
            S::Func(f) if self.c().blocks.len() > 1 => {
                self.copy_block_func(f.name.as_deref().expect("named"))?
            }
            S::Func(_) | S::Empty => {}
            S::Class(c) => {
                let m = self.mark();
                let name = c.name.as_deref().expect("named");
                let r = self.class(c, name, None)?;
                self.store_var(name, r, true)?;
                self.release(m);
            }
            S::ForEach { how, kind, target, value, body } => {
                self.for_each(*how, *kind, target, value, body)?
            }
            S::Return(Some(e)) => self.return_value(e)?,
            S::Return(e) => {
                let m = self.mark();
                let r = match e {
                    Some(e) => self.expr(e, None)?,
                    None => {
                        let r = self.alloc()?;
                        self.emit(Op::LoadUndef, &[r as i64]);
                        r
                    }
                };
                self.exit(Exit::Return, Some(r))?;
                self.release(m);
            }
            S::If(test, then, other) => {
                let skip = self.cond_jump(test, false)?;
                self.stmt(then)?;
                if let Some(other) = other {
                    let end = self.jump(Op::Jmp, &[]);
                    self.patch(skip);
                    self.stmt(other)?;
                    self.patch(end);
                } else {
                    self.patch(skip);
                }
            }
            S::Block(b) => self.block(b, false)?,
            S::With(_, b) => self.stmt(b)?,
            S::While(test, body) => {
                self.push_jumps(true, true);
                let to_test = self.jump(Op::Jmp, &[]);
                let top = self.pc();
                self.stmt(body)?;
                self.patch_continues();
                self.patch(to_test);
                let at = self.cond_jump(test, true)?;
                self.patch_to(at, top);
                self.pop_jumps();
            }
            S::DoWhile(body, test) => {
                self.push_jumps(true, true);
                let top = self.pc();
                self.stmt(body)?;
                self.patch_continues();
                let at = self.cond_jump(test, true)?;
                self.patch_to(at, top);
                self.pop_jumps();
            }
            S::For { init, test, update, body } => {
                let names = match init.as_deref() {
                    Some(Stmt {
                        kind: S::Decl(k @ (DeclKind::Let | DeclKind::Const), list),
                        ..
                    }) => declared(list).into_iter().map(|n| (n, *k)).collect(),
                    _ => Vec::new(),
                };
                self.enter_block(&[], names, Vec::new(), false)?;
                let per_turn = self.c().blocks.last().expect("block").runtime;
                if let Some(i) = init {
                    self.stmt(i)?;
                }
                if !per_turn
                    && let (Some(t), Some(u)) = (test, update)
                    && let Some((r, limit)) = self.counting_loop(t, u)
                {
                    // Test once on the way in, then `IncJmpLt` at the bottom
                    // does the update and the test together.
                    self.push_jumps(true, true);
                    let exit = self.cond_jump(t, false)?;
                    let top = self.pc();
                    self.stmt(body)?;
                    self.patch_continues();
                    let m = self.mark();
                    let y = self.expr(limit, None)?;
                    self.jump_back(Op::IncJmpLt, &[r as i64, y as i64], top);
                    self.release(m);
                    self.patch(exit);
                    self.pop_jumps();
                    self.exit_block();
                    return Ok(());
                }
                self.push_jumps(true, true);
                let to_test = self.jump(Op::Jmp, &[]);
                let top = self.pc();
                self.stmt(body)?;
                self.patch_continues();
                if per_turn {
                    // Each turn of the loop gets its own copy of the `let`s.
                    self.emit(Op::CopyScope, &[]);
                }
                if let Some(u) = update {
                    self.effect(u)?;
                }
                self.patch(to_test);
                match test {
                    Some(t) => {
                        let at = self.cond_jump(t, true)?;
                        self.patch_to(at, top);
                    }
                    None => self.jump_back(Op::Jmp, &[], top),
                }
                self.pop_jumps();
                self.exit_block();
            }
            S::Break(label) => {
                let i = self.find_jump(label.as_deref(), false)?;
                self.exit(Exit::Break(i), None)?;
            }
            S::Continue(label) => {
                let i = self.find_jump(label.as_deref(), true)?;
                self.exit(Exit::Continue(i), None)?;
            }
            S::Throw(e) => {
                let m = self.mark();
                let r = self.expr(e, None)?;
                self.emit(Op::Throw, &[r as i64]);
                self.release(m);
            }
            S::Try { block, param, catch, finally } => {
                self.try_stmt(block, param.as_ref(), catch.as_deref(), finally.as_deref())?
            }
            S::Switch(value, cases, body) => self.switch(value, cases, body)?,
            S::Labeled(label, body) => {
                self.c().pending_labels.push(label.clone());
                if matches!(
                    body.kind,
                    S::While(..)
                        | S::DoWhile(..)
                        | S::For { .. }
                        | S::ForEach { .. }
                        | S::Labeled(..)
                ) {
                    self.stmt(body)?;
                } else {
                    self.push_jumps(false, false);
                    self.stmt(body)?;
                    self.pop_jumps();
                }
            }
        }
        Ok(())
    }

    /// `return e`. `return c ? a : b` becomes two returns, one per branch,
    /// so neither branch copies its value or jumps to a shared return.
    fn return_value(&mut self, e: &Expr) -> R<()> {
        if let E::Cond(test, a, b) = &e.kind {
            self.line(e.line);
            let skip = self.cond_jump(test, false)?;
            self.return_value(a)?;
            self.patch(skip);
            return self.return_value(b);
        }
        let m = self.mark();
        let r = self.expr(e, None)?;
        self.exit(Exit::Return, Some(r))?;
        self.release(m);
        Ok(())
    }

    /// For `i < limit` and `i++` (or `++i`), where `i` is a plain register
    /// variable and `limit` a number or another such variable: `i`'s
    /// register and `limit`. Reading `limit` before or after the `++` then
    /// gives the same value, so the two can be one instruction.
    fn counting_loop<'e>(&mut self, test: &'e Expr, update: &Expr) -> Option<(u8, &'e Expr)> {
        let (E::Binary(Bin::Lt, a, limit), E::Update { inc: true, target, .. }) =
            (&test.kind, &update.kind)
        else {
            return None;
        };
        let (E::Ident(i), E::Ident(j)) = (&a.kind, &target.kind) else { return None };
        let Var::Reg(r, false, DeclKind::Var | DeclKind::Let) = self.resolve(i) else {
            return None;
        };
        let plain = match &limit.kind {
            E::Num(_) => true,
            E::Ident(n) => n != i && matches!(self.resolve(n), Var::Reg(_, false, _)),
            _ => false,
        };
        (i == j && plain).then_some((r, &**limit))
    }

    fn push_jumps(&mut self, is_loop: bool, plain_break: bool) {
        let scopes = self.runtime_scopes();
        let c = self.c();
        let labels = std::mem::take(&mut c.pending_labels);
        let finallys = c.finallys.len();
        c.jumps.push(JumpCtx {
            labels,
            is_loop,
            plain_break,
            breaks: Vec::new(),
            continues: Vec::new(),
            scopes,
            finallys,
            turn_finallys: finallys,
        });
    }

    fn patch_continues(&mut self) {
        let list = std::mem::take(&mut self.c().jumps.last_mut().expect("loop").continues);
        list.into_iter().for_each(|at| self.patch(at));
    }

    fn pop_jumps(&mut self) {
        let j = self.c().jumps.pop().expect("jump context");
        j.breaks.into_iter().for_each(|at| self.patch(at));
    }

    fn find_jump(&mut self, label: Option<&str>, is_continue: bool) -> R<usize> {
        let found = self.c().jumps.iter().rposition(|j| match label {
            Some(l) => j.labels.iter().any(|m| m == l),
            None => {
                if is_continue {
                    j.is_loop
                } else {
                    j.plain_break
                }
            }
        });
        match found {
            Some(i) if !is_continue || self.c().jumps[i].is_loop => Ok(i),
            _ => self.err(match (label, is_continue) {
                (Some(_), _) => "unknown label",
                (None, true) => "'continue' outside a loop",
                (None, false) => "'break' outside a loop or switch",
            }),
        }
    }

    /// Leaves by `break`, `continue` or `return`, running any `finally`
    /// blocks in between first.
    fn exit(&mut self, exit: Exit, val: Option<u8>) -> R<()> {
        let target_finallys = match exit {
            Exit::Break(i) => self.c().jumps[i].finallys,
            Exit::Continue(i) => self.c().jumps[i].turn_finallys,
            Exit::Return => 0,
        };
        if self.c().finallys.len() > target_finallys {
            let c = self.c();
            let f = c.finallys.last_mut().expect("finally");
            let k = match f.exits.iter().position(|e| *e == exit) {
                Some(k) => k,
                None => {
                    f.exits.push(exit);
                    f.exits.len() - 1
                }
            };
            let (kind, fv) = (f.kind, f.val);
            if let Some(v) = val
                && v != fv
            {
                self.emit(Op::Mov, &[fv as i64, v as i64]);
            }
            self.emit(Op::LoadInt, &[kind as i64, 2 + k as i64]);
            let at = self.jump(Op::Jmp, &[]);
            self.c().finallys.last_mut().expect("finally").entries.push(at);
            return Ok(());
        }
        match exit {
            Exit::Return => {
                let v = val.expect("value");
                if self.c().f.derived {
                    // What is not an object leaves `this` the result.
                    let r = self.alloc()?;
                    self.emit(Op::Mov, &[r as i64, v as i64]);
                    let given = self.jump(Op::JmpObj, &[v as i64]);
                    self.this(Some(r))?;
                    self.patch(given);
                    self.emit(Op::Ret, &[r as i64]);
                    return Ok(());
                }
                self.emit(Op::Ret, &[v as i64]);
            }
            Exit::Break(i) | Exit::Continue(i) => {
                let pops = self.runtime_scopes() - self.c().jumps[i].scopes;
                for _ in 0..pops {
                    self.emit(Op::PopScope, &[]);
                }
                let at = self.jump(Op::Jmp, &[]);
                let j = &mut self.c().jumps[i];
                if matches!(exit, Exit::Break(_)) {
                    j.breaks.push(at)
                } else {
                    j.continues.push(at)
                }
            }
        }
        Ok(())
    }

    fn try_stmt(
        &mut self,
        block: &[Stmt],
        param: Option<&Expr>,
        catch: Option<&[Stmt]>,
        finally: Option<&[Stmt]>,
    ) -> R<()> {
        let m = self.mark();
        let env = self.alloc()?;
        self.emit(Op::GetEnv, &[env as i64]);
        let fin = match finally {
            Some(_) => {
                let (kind, val) = (self.alloc()?, self.alloc()?);
                self.c().finallys.push(FinallyCtx {
                    kind,
                    val,
                    exits: Vec::new(),
                    entries: Vec::new(),
                });
                Some((kind, val))
            }
            None => None,
        };
        let start = self.pc();
        self.block(block, false)?;
        let try_end = self.pc();
        if let Some(body) = catch {
            let skip = self.jump(Op::Jmp, &[]);
            let target = self.pc();
            let reg = self.alloc()?;
            self.c().f.handlers.push(Handler {
                start: start as u32,
                end: try_end as u32,
                target: target as u32,
                reg,
            });
            self.emit(Op::SetEnv, &[env as i64]);
            let lex = lexical(body);
            let mut names = Vec::new();
            if let Some(p) = param {
                pattern_names(p, &mut names);
            }
            if let Some(p) = names.iter().find(|p| lex.iter().any(|(n, _)| n == *p)) {
                return self.redeclared(body, p);
            }
            match param.map(|p| &p.kind) {
                None => self.enter_block(body, lex, Vec::new(), false)?,
                Some(E::Ident(p)) => {
                    self.enter_block(body, lex, vec![(p.clone(), reg)], false)?;
                }
                Some(_) => {
                    let names = names.into_iter().map(|n| (n, DeclKind::Var));
                    self.enter_block(&[], names.collect(), Vec::new(), false)?;
                    self.bind(param.expect("a pattern"), reg, true)?;
                    self.block(body, false)?;
                    self.exit_block();
                }
            }
            if let None | Some(E::Ident(_)) = param.map(|p| &p.kind) {
                self.stmts(body)?;
                self.exit_block();
            }
            self.patch(skip);
        }
        let catch_end = self.pc();
        if let (Some(body), Some((kind, val))) = (finally, fin) {
            self.emit(Op::LoadInt, &[kind as i64, 0]);
            let normal = self.jump(Op::Jmp, &[]);
            let target = self.pc();
            self.c().f.handlers.push(Handler {
                start: start as u32,
                end: catch_end as u32,
                target: target as u32,
                reg: val,
            });
            self.emit(Op::LoadInt, &[kind as i64, 1]);
            self.patch(normal);
            let f = self.c().finallys.pop().expect("finally");
            f.entries.into_iter().for_each(|at| self.patch(at));
            self.emit(Op::SetEnv, &[env as i64]);
            self.block(body, false)?;
            // Continue whatever was happening before the `finally` ran.
            let t = self.alloc()?;
            for (k, exit) in f.exits.iter().enumerate() {
                self.emit(Op::LoadInt, &[t as i64, 2 + k as i64]);
                self.emit(Op::StrictNe, &[t as i64, kind as i64, t as i64]);
                let skip = self.jump(Op::JmpTrue, &[t as i64]);
                self.exit(*exit, Some(val))?;
                self.patch(skip);
            }
            self.emit(Op::LoadInt, &[t as i64, 1]);
            self.emit(Op::StrictNe, &[t as i64, kind as i64, t as i64]);
            let skip = self.jump(Op::JmpTrue, &[t as i64]);
            self.emit(Op::Throw, &[val as i64]);
            self.patch(skip);
        }
        self.release(m);
        Ok(())
    }

    fn switch(&mut self, value: &Expr, cases: &[(Option<Expr>, usize)], body: &[Stmt]) -> R<()> {
        let m = self.mark();
        let d = self.alloc()?;
        self.expr(value, Some(d))?;
        // All cases share one block.
        let lex = self.block_names(body)?;
        self.enter_block(body, lex, Vec::new(), true)?;
        let mut jumps = Vec::new();
        for (test, _) in cases {
            if let Some(t) = test {
                let m = self.mark();
                let r = self.alloc()?;
                self.expr(t, Some(r))?;
                self.emit(Op::StrictEq, &[r as i64, d as i64, r as i64]);
                jumps.push(Some(self.jump(Op::JmpTrue, &[r as i64])));
                self.release(m);
            } else {
                jumps.push(None);
            }
        }
        let otherwise = self.jump(Op::Jmp, &[]);
        self.push_jumps(false, true);
        let mut default = None;
        for (k, ((_, start), j)) in cases.iter().zip(jumps).enumerate() {
            match j {
                Some(at) => self.patch(at),
                None => default = Some(self.pc()),
            }
            let end = cases.get(k + 1).map_or(body.len(), |c| c.1);
            self.stmts(&body[*start..end])?;
        }
        match default {
            Some(t) => self.patch_to(otherwise, t),
            None => self.patch(otherwise),
        }
        self.pop_jumps();
        self.exit_block();
        self.release(m);
        Ok(())
    }

    // ----- expressions -----

    /// Compiles a value that will be stored under `hint`, so an unnamed
    /// function gets that name.
    fn named_expr(&mut self, e: &Expr, dst: Option<u8>, hint: &str) -> R<u8> {
        match &e.kind {
            E::Func(f) if f.name.is_none() => self.closure(f, hint, true, dst),
            E::Class(c) if c.name.is_none() => self.class(c, hint, dst),
            _ => self.expr(e, dst),
        }
    }

    /// Compiles an expression. The value ends up in `dst` if given;
    /// otherwise in the returned register (maybe a variable's own).
    fn expr(&mut self, e: &Expr, dst: Option<u8>) -> R<u8> {
        self.line(e.line);
        match &e.kind {
            E::Num(n) => {
                let f = &self.c().f;
                let k = f.consts.iter().position(|c| c.as_num().to_bits() == n.to_bits());
                if let (None, Some(k)) = (dst, k) {
                    return Ok(f.params + k as u8);
                }
                let d = self.target(dst)?;
                self.load_num(d, *n)?;
                Ok(d)
            }
            E::Str(s) => {
                let d = self.target(dst)?;
                let a = self.atom(s)?;
                self.emit(Op::LoadStr, &[d as i64, a]);
                Ok(d)
            }
            E::Bool(b) => self.simple(if *b { Op::LoadTrue } else { Op::LoadFalse }, dst),
            E::Null => self.simple(Op::LoadNull, dst),
            E::This => self.this(dst),
            E::Ident(n) => self.load_var(n, dst),
            E::Template(pieces, exprs) => self.template(pieces, exprs, dst),
            E::Array(items) => {
                let arr = self.target(dst)?;
                let m = self.mark();
                // `[...xs, x]` may read what `arr` held.
                let to = if dst.is_some() && !items.is_empty() { self.alloc()? } else { arr };
                self.emit(Op::NewArray, &[to as i64]);
                self.push_all(to, items.iter().map(Option::as_ref))?;
                self.copy_to(to, Some(arr))?;
                self.release(m);
                Ok(arr)
            }
            E::Object(props) => self.object(props, dst),
            E::Class(c) => self.class(c, "", dst),
            E::Func(f) => self.closure(f, "", true, dst),
            E::Unary(op, a) => self.unary(*op, a, dst),
            E::Update { inc, prefix, target } => self.update(*inc, *prefix, target, dst),
            E::Binary(op, a, b) => {
                let d = self.target(dst)?;
                let m = self.mark();
                if !matches!(a.kind, E::Binary(..)) {
                    let x = self.operand(a, b.assigns())?;
                    let y = self.expr(b, None)?;
                    self.emit(bin_op(*op), &[d as i64, x as i64, y as i64]);
                    self.release(m);
                    return Ok(d);
                }
                // A chain like `a + b + c + ...` is walked as a list, not by
                // recursion: one register holds the running result, so long
                // chains need neither many registers nor a deep stack.
                let mut chain = vec![(*op, &**b)];
                let mut first = &**a;
                while let E::Binary(o, l, r) = &first.kind {
                    chain.push((*o, &**r));
                    first = l;
                }
                // `d` may be a variable the chain reads, so it is written last.
                let t = if dst.is_none() { d } else { self.alloc()? };
                let mut acc = self.operand(first, chain.iter().any(|(_, r)| r.assigns()))?;
                for (k, (o, r)) in chain.iter().rev().enumerate() {
                    let m2 = self.mark();
                    let y = self.expr(r, None)?;
                    let out = if k + 1 == chain.len() { d } else { t };
                    self.emit(bin_op(*o), &[out as i64, acc as i64, y as i64]);
                    acc = t;
                    self.release(m2);
                }
                self.release(m);
                Ok(d)
            }
            E::Logical(op, a, b) => {
                let d = self.target(dst)?;
                self.expr(a, Some(d))?;
                let skip = self.logic_jump(*op, d);
                self.expr(b, Some(d))?;
                self.patch(skip);
                Ok(d)
            }
            E::Big(n) => {
                let d = self.target(dst)?;
                let units: Vec<u16> = n.encode_utf16().collect();
                let a = self.atom(&units)?;
                self.emit(Op::LoadBig, &[d as i64, a]);
                Ok(d)
            }
            E::Regex(body, flags) => {
                let d = self.target(dst)?;
                let (body, flags) = (self.name(body)?, self.name(flags)?);
                self.emit(Op::LoadRegex, &[d as i64, body, flags]);
                Ok(d)
            }
            E::Spread(_) => self.err("'...' cannot stand here"),
            E::Default(a, b) => {
                let d = self.target(dst)?;
                self.expr(a, Some(d))?;
                let skip = self.jump(Op::JmpDefined, &[d as i64]);
                self.expr(b, Some(d))?;
                self.patch(skip);
                Ok(d)
            }
            E::Rest(n) => {
                let d = self.target(dst)?;
                let from = self.c().f.args.expect("the arguments");
                self.emit(Op::RestArgs, &[d as i64, from as i64, *n as i64]);
                Ok(d)
            }
            E::Tagged(f, pieces, exprs) => self.tagged(f, pieces, exprs, dst),
            E::Chain(x) => {
                let d = self.target(dst)?;
                self.c().chains.push(Vec::new());
                self.expr(x, Some(d))?;
                self.end_chain(d, Op::LoadUndef);
                Ok(d)
            }
            E::Link(x) => {
                let r = self.expr(x, dst)?;
                self.link(r)?;
                Ok(r)
            }
            E::Delete(x) => self.delete(x, dst),
            E::Yield(value, false) => {
                let d = self.target(dst)?;
                let m = self.mark();
                let v = self.alloc()?;
                match value {
                    Some(x) => self.expr(x, Some(v))?,
                    None => self.simple(Op::LoadUndef, Some(v))?,
                };
                if self.c().f.kind == FnKind::AsyncGenerator {
                    self.wait(v, v)?;
                }
                self.pause(v, v, 0)?;
                self.copy_to(v, Some(d))?;
                self.release(m);
                Ok(d)
            }
            E::Yield(value, true) => self.yield_all(value.as_ref().expect("a value"), dst),
            E::Await(x) => {
                let d = self.target(dst)?;
                let m = self.mark();
                let v = self.alloc()?;
                self.expr(x, Some(v))?;
                self.wait(v, v)?;
                self.copy_to(v, Some(d))?;
                self.release(m);
                Ok(d)
            }
            E::Super(key) => {
                let d = self.target(dst)?;
                let m = self.mark();
                let (home, k, this) = self.super_place(key)?;
                self.emit(Op::SuperGet, &[d as i64, home as i64, k as i64, this as i64]);
                self.release(m);
                Ok(d)
            }
            E::SuperCall(args) => self.super_call(args, dst),
            E::Private(o, name) => {
                let d = self.target(dst)?;
                let m = self.mark();
                let o = self.operand(o, false)?;
                let k = self.load_var(&format!("#{name}"), None)?;
                self.emit(Op::GetElem, &[d as i64, o as i64, k as i64]);
                self.release(m);
                Ok(d)
            }
            E::HasPrivate(name, o) => {
                let d = self.target(dst)?;
                let m = self.mark();
                let o = self.operand(o, false)?;
                let k = self.load_var(&format!("#{name}"), None)?;
                self.emit(Op::In, &[d as i64, k as i64, o as i64]);
                self.release(m);
                Ok(d)
            }
            E::Import(x) => {
                let d = self.target(dst)?;
                let m = self.mark();
                let v = self.operand(x, false)?;
                let meta = match self.resolve("%meta") {
                    Var::Global => self.simple(Op::LoadUndef, None)?,
                    _ => self.load_var("%meta", None)?,
                };
                self.emit(Op::Import, &[d as i64, v as i64, meta as i64]);
                self.release(m);
                Ok(d)
            }
            E::Assign(op, target, value) => self.assign(*op, target, value, dst),
            E::Cond(test, a, b) => {
                let d = self.target(dst)?;
                let skip = self.cond_jump(test, false)?;
                self.expr(a, Some(d))?;
                let end = self.jump(Op::Jmp, &[]);
                self.patch(skip);
                self.expr(b, Some(d))?;
                self.patch(end);
                Ok(d)
            }
            E::Call(callee, args) => self.call(callee, args, dst, false),
            E::New(callee, args) => self.call(callee, args, dst, true),
            E::Member(obj, name) => {
                let d = self.target(dst)?;
                let m = self.mark();
                let o = self.expr(obj, None)?;
                let a = self.name(name)?;
                self.emit(Op::GetProp, &[d as i64, o as i64, a]);
                self.release(m);
                Ok(d)
            }
            E::Index(obj, key) => {
                let d = self.target(dst)?;
                let m = self.mark();
                let o = self.operand(obj, key.assigns())?;
                let k = self.expr(key, None)?;
                self.emit(Op::GetElem, &[d as i64, o as i64, k as i64]);
                self.release(m);
                Ok(d)
            }
            E::Seq(es) => {
                let (last, first) = es.split_last().expect("items");
                for x in first {
                    let m = self.mark();
                    self.expr(x, None)?;
                    self.release(m);
                }
                self.expr(last, dst)
            }
        }
    }

    fn simple(&mut self, op: Op, dst: Option<u8>) -> R<u8> {
        let d = self.target(dst)?;
        self.emit(op, &[d as i64]);
        Ok(d)
    }

    /// Compiles a left operand. When the right side might change a
    /// variable, the left value is copied first so it cannot change.
    fn operand(&mut self, e: &Expr, protect: bool) -> R<u8> {
        if protect {
            let t = self.alloc()?;
            self.expr(e, Some(t))
        } else {
            self.expr(e, None)
        }
    }

    fn logic_jump(&mut self, op: Logic, r: u8) -> usize {
        let ins = match op {
            Logic::And => Op::JmpFalse,
            Logic::Or => Op::JmpTrue,
            Logic::Nullish => Op::JmpNotNullish,
        };
        self.jump(ins, &[r as i64])
    }

    fn template(&mut self, pieces: &[Vec<u16>], exprs: &[Expr], dst: Option<u8>) -> R<u8> {
        let acc = self.target(dst)?;
        let m = self.mark();
        let t = self.alloc()?;
        let a = self.atom(&pieces[0])?;
        self.emit(Op::LoadStr, &[acc as i64, a]);
        for (x, piece) in exprs.iter().zip(&pieces[1..]) {
            let v = self.expr(x, Some(t))?;
            self.emit(Op::ToStr, &[t as i64, v as i64]);
            self.emit(Op::Add, &[acc as i64, acc as i64, t as i64]);
            if !piece.is_empty() {
                let a = self.atom(piece)?;
                self.emit(Op::LoadStr, &[t as i64, a]);
                self.emit(Op::Add, &[acc as i64, acc as i64, t as i64]);
            }
        }
        self.release(m);
        Ok(acc)
    }

    fn unary(&mut self, op: Unary, a: &Expr, dst: Option<u8>) -> R<u8> {
        let d = self.target(dst)?;
        let m = self.mark();
        let x = match (&a.kind, op) {
            (E::Ident(n), Unary::Typeof) if self.withs() > self.past => {
                let t = self.alloc()?;
                self.typeof_with(n, t)?;
                t
            }
            // `typeof x` on a missing global gives "undefined", not an error.
            (E::Ident(n), Unary::Typeof) if matches!(self.resolve(n), Var::Global) => {
                let t = self.alloc()?;
                let a = self.name(n)?;
                self.emit(Op::GetGlobalSoft, &[t as i64, a]);
                t
            }
            _ => self.expr(a, None)?,
        };
        match op {
            Unary::Neg => self.emit(Op::Neg, &[d as i64, x as i64]),
            Unary::Plus => self.emit(Op::Plus, &[d as i64, x as i64]),
            Unary::BitNot => self.emit(Op::BitNot, &[d as i64, x as i64]),
            Unary::Not => self.emit(Op::Not, &[d as i64, x as i64]),
            Unary::Typeof => self.emit(Op::Typeof, &[d as i64, x as i64]),
            Unary::Void => self.emit(Op::LoadUndef, &[d as i64]),
        };
        self.release(m);
        Ok(d)
    }

    /// A place that can be assigned to, with its parts already computed.
    fn place(&mut self, target: &Expr, protect: bool) -> R<Place> {
        Ok(match &target.kind {
            E::Ident(n) => Place::Var(n.clone()),
            E::Member(o, name) => {
                let o = self.operand(o, protect)?;
                Place::Prop(o, self.name(name)?)
            }
            E::Index(o, k) => {
                let o = self.operand(o, protect || k.assigns())?;
                let k = self.operand(k, protect)?;
                Place::Elem(o, k)
            }
            E::Private(o, name) => {
                let o = self.operand(o, protect)?;
                Place::Elem(o, self.load_var(&format!("#{name}"), None)?)
            }
            E::Super(key) => {
                let (home, k, this) = self.super_place(key)?;
                Place::Super(home, k, this)
            }
            _ => return self.err("invalid assignment target"),
        })
    }

    fn read_place(&mut self, p: &Place, dst: u8) -> R<()> {
        match p {
            Place::Var(n) => {
                self.load_var(n, Some(dst))?;
            }
            Place::Prop(o, a) => {
                self.emit(Op::GetProp, &[dst as i64, *o as i64, *a]);
            }
            Place::Elem(o, k) => {
                self.emit(Op::GetElem, &[dst as i64, *o as i64, *k as i64]);
            }
            Place::Super(home, k, this) => {
                self.emit(Op::SuperGet, &[dst as i64, *home as i64, *k as i64, *this as i64]);
            }
        }
        Ok(())
    }

    fn write_place(&mut self, p: &Place, src: u8) -> R<()> {
        match p {
            Place::Var(n) => self.store_var(n, src, false)?,
            Place::Prop(o, a) => {
                self.emit(Op::SetProp, &[*o as i64, *a, src as i64]);
            }
            Place::Elem(o, k) | Place::Super(_, k, o) => {
                self.emit(Op::SetElem, &[*o as i64, *k as i64, src as i64]);
            }
        }
        Ok(())
    }

    fn assign(&mut self, op: AssignOp, target: &Expr, value: &Expr, dst: Option<u8>) -> R<u8> {
        if let (AssignOp::Plain, E::Ident(n)) = (op, &target.kind) {
            return self.assign_var(n, value, dst, false);
        }
        if let (AssignOp::Plain, E::Array(_) | E::Object(_)) = (op, &target.kind) {
            let m = self.mark();
            let r = self.alloc()?;
            self.expr(value, Some(r))?;
            self.bind(target, r, false)?;
            self.release(m);
            let d = self.target(dst)?;
            return self.copy_to(r, Some(d));
        }
        // `s += i` on a plain register variable works in place.
        if let (AssignOp::Op(bin), E::Ident(n)) = (op, &target.kind)
            && let Var::Reg(r, false, DeclKind::Var | DeclKind::Let) = self.resolve(n)
            && !value.assigns()
        {
            let m = self.mark();
            let v = self.expr(value, None)?;
            self.emit(bin_op(bin), &[r as i64, r as i64, v as i64]);
            self.release(m);
            return self.copy_to(r, dst);
        }
        let d = self.target(dst)?;
        let m = self.mark();
        let place = self.place(target, value.assigns())?;
        // Work in a fresh register: a given `dst` may be a variable the value reads.
        let t = if dst.is_some() { self.alloc()? } else { d };
        match op {
            AssignOp::Plain => {
                let hint = if let E::Member(_, n) = &target.kind { n.as_str() } else { "" };
                self.named_expr(value, Some(t), hint)?;
                self.write_place(&place, t)?;
            }
            AssignOp::Op(bin) => {
                self.read_place(&place, t)?;
                let v = self.expr(value, None)?;
                self.emit(bin_op(bin), &[t as i64, t as i64, v as i64]);
                self.write_place(&place, t)?;
            }
            AssignOp::Logic(l) => {
                self.read_place(&place, t)?;
                let skip = self.logic_jump(l, t);
                let hint = if let E::Ident(n) = &target.kind { n.as_str() } else { "" };
                self.named_expr(value, Some(t), hint)?;
                self.write_place(&place, t)?;
                self.patch(skip);
            }
        }
        self.copy_to(t, Some(d))?;
        self.release(m);
        Ok(d)
    }

    /// Compiles an expression whose value is not used. `i++` then needs
    /// no copy of the old value.
    fn effect(&mut self, e: &Expr) -> R<()> {
        let m = self.mark();
        match &e.kind {
            E::Update { inc, target, .. } => self.update(*inc, true, target, None)?,
            _ => self.expr(e, None)?,
        };
        self.release(m);
        Ok(())
    }

    fn update(&mut self, inc: bool, prefix: bool, target: &Expr, dst: Option<u8>) -> R<u8> {
        let op = if inc { Op::Inc } else { Op::Dec };
        // A plain register variable is changed in place.
        if let E::Ident(n) = &target.kind
            && let Var::Reg(r, false, DeclKind::Var | DeclKind::Let) = self.resolve(n)
        {
            if prefix {
                self.emit(op, &[r as i64, r as i64]);
                return self.copy_to(r, dst);
            }
            let d = self.target(dst)?;
            self.emit(Op::Plus, &[d as i64, r as i64]);
            self.emit(op, &[r as i64, d as i64]);
            return Ok(d);
        }
        let d = self.target(dst)?;
        let m = self.mark();
        let place = self.place(target, false)?;
        let (old, new) = (self.alloc()?, self.alloc()?);
        self.read_place(&place, old)?;
        if prefix {
            self.emit(op, &[new as i64, old as i64]);
        } else {
            self.emit(Op::Plus, &[old as i64, old as i64]);
            self.emit(op, &[new as i64, old as i64]);
        }
        self.write_place(&place, new)?;
        self.copy_to(if prefix { new } else { old }, Some(d))?;
        self.release(m);
        Ok(d)
    }

    fn call(&mut self, callee: &Expr, args: &[Expr], dst: Option<u8>, construct: bool) -> R<u8> {
        let d = self.target(dst)?;
        let m = self.mark();
        let protect = args.iter().any(Expr::assigns);
        let (f, this) = match construct {
            true => (self.operand(callee, protect)?, None),
            false => self.callee(callee, protect)?,
        };
        // Many arguments, or `...`, go in an array instead of registers.
        let room = 250usize.saturating_sub(self.mark() as usize);
        if args.len() > room.min(60) || args.iter().any(|a| matches!(a.kind, E::Spread(_))) {
            let list = self.alloc()?;
            self.emit(Op::NewArray, &[list as i64]);
            self.push_all(list, args.iter().map(Some))?;
            self.line(callee.line);
            let this = match this {
                Some(o) => o,
                None => self.simple(Op::LoadUndef, None)?,
            };
            match construct {
                true => self.emit(Op::NewSpread, &[d as i64, f as i64, list as i64]),
                false => self.emit(Op::CallSpread, &[d as i64, f as i64, this as i64, list as i64]),
            };
            self.release(m);
            return Ok(d);
        }
        let base = self.mark();
        for _ in args {
            self.alloc()?;
        }
        for (i, a) in args.iter().enumerate() {
            self.expr(a, Some((base + i as u16) as u8))?;
        }
        self.line(callee.line);
        let (argc, base) = (args.len() as i64, base as i64);
        match this {
            Some(o) => self.emit(Op::CallMethod, &[d as i64, f as i64, o as i64, argc, base]),
            None if construct => self.emit(Op::New, &[d as i64, f as i64, argc, base]),
            None => self.emit(Op::Call, &[d as i64, f as i64, argc, base]),
        };
        self.release(m);
        Ok(d)
    }
}

#[path = "compile_more.rs"]
mod more;

/// An assignment target.
enum Place {
    Var(String),
    Prop(u8, i64),
    Elem(u8, u8),
    /// `super[key]`: the object to look above, the key, and `this`.
    Super(u8, u8, u8),
}

fn bin_op(op: Bin) -> Op {
    match op {
        Bin::Add => Op::Add,
        Bin::Sub => Op::Sub,
        Bin::Mul => Op::Mul,
        Bin::Div => Op::Div,
        Bin::Mod => Op::Mod,
        Bin::Exp => Op::Exp,
        Bin::BitAnd => Op::BitAnd,
        Bin::BitOr => Op::BitOr,
        Bin::BitXor => Op::BitXor,
        Bin::Shl => Op::Shl,
        Bin::Shr => Op::Shr,
        Bin::UShr => Op::UShr,
        Bin::Eq => Op::Eq,
        Bin::Ne => Op::Ne,
        Bin::StrictEq => Op::StrictEq,
        Bin::StrictNe => Op::StrictNe,
        Bin::Lt => Op::Lt,
        Bin::Le => Op::Le,
        Bin::Gt => Op::Gt,
        Bin::Ge => Op::Ge,
        Bin::InstanceOf => Op::InstanceOf,
        Bin::In => Op::In,
    }
}
