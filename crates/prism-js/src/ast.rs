// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The syntax tree the parser builds and the compiler reads.
//!
//! Every statement and expression keeps its line number, so errors can
//! say where they happened.

use std::sync::{Arc, OnceLock};

/// How a function runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FnKind {
    #[default]
    Plain,
    Generator,
    Async,
    AsyncGenerator,
}

/// A function: its name, parameter names and body.
///
/// Parameters that are more than a name (`{ a, b }`, `c = 1`, `...rest`)
/// become plain ones here, and `body` starts with statements that take
/// them apart.
#[derive(Debug, Default)]
pub struct Function {
    pub name: Option<String>,
    pub params: Vec<String>,
    pub body: Vec<Stmt>,
    pub arrow: bool,
    pub line: u32,
    pub kind: FnKind,
    /// How many parameters come before the first with a default or a rest.
    pub length: u8,
    /// A method, getter or setter: it cannot be used with `new`.
    pub method: bool,
    /// The constructor of a class, which needs `new`.
    pub class: bool,
    /// The constructor of a class with `extends`: `this` is set by `super()`.
    pub derived: bool,
    pub strict: bool,
    /// It (or an arrow function in it) mentions `arguments`, or takes a
    /// rest parameter.
    pub args: bool,
    pub rest: bool,
    /// It (or an arrow function in it) needs `new.target`.
    pub new_target: bool,
    /// What it is written as.
    pub text: Option<Text>,
    /// See [`crate::compiler::names_in`].
    pub names: OnceLock<Box<[u64]>>,
}

/// A part of a script: a function from its `(` on, an arrow function, or a
/// class from its name on.
#[derive(Clone)]
pub struct Text {
    pub source: Arc<str>,
    /// Counted in characters.
    pub from: usize,
    pub to: usize,
}

impl Text {
    pub fn get(&self) -> String {
        let all = self.source.chars().skip(self.from);
        all.take(self.to.saturating_sub(self.from)).collect()
    }
}

impl std::fmt::Debug for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}..{}", self.from, self.to)
    }
}

/// What a class body defines, in order.
#[derive(Debug)]
pub struct Member {
    pub key: Key,
    pub fixed: bool,
    pub what: Part,
}

/// One member of a class.
#[derive(Debug)]
pub enum Part {
    Method(Expr),
    Getter(Expr),
    Setter(Expr),
    /// A field, with its value if it has one.
    Field(Option<Expr>),
    /// `static { ... }`
    Block(Expr),
}

#[derive(Debug)]
pub struct Class {
    pub name: Option<String>,
    pub parent: Option<Expr>,
    pub constructor: Arc<Function>,
    pub members: Vec<Member>,
    /// The private names it declares.
    pub private: Vec<String>,
}

/// `var`, `let` or `const`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DeclKind {
    Var,
    Let,
    Const,
}

#[derive(Debug)]
pub struct Stmt {
    pub line: u32,
    pub kind: S,
}

/// The loops over what something holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Each {
    In,
    Of,
    AwaitOf,
}

/// Statement kinds.
#[derive(Debug)]
pub enum S {
    Expr(Expr),
    /// Each declares a name or takes a value apart into names.
    Decl(DeclKind, Vec<(Expr, Option<Expr>)>),
    Func(Arc<Function>),
    Class(Class),
    Return(Option<Expr>),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    Block(Vec<Stmt>),
    /// A `with` body, and the hidden variable that has its object.
    With(String, Box<Stmt>),
    While(Expr, Box<Stmt>),
    DoWhile(Box<Stmt>, Expr),
    For {
        init: Option<Box<Stmt>>,
        test: Option<Expr>,
        update: Option<Expr>,
        body: Box<Stmt>,
    },
    /// `for (target of value)`, or `in` it. `kind` is `None` when the
    /// target is not declared here.
    ForEach {
        how: Each,
        kind: Option<DeclKind>,
        target: Expr,
        value: Expr,
        body: Box<Stmt>,
    },
    Break(Option<String>),
    Continue(Option<String>),
    Throw(Expr),
    Try {
        block: Vec<Stmt>,
        param: Option<Expr>,
        catch: Option<Vec<Stmt>>,
        finally: Option<Vec<Stmt>>,
    },
    /// The value switched on; each case's test (`None` is `default`) and
    /// where its statements start in the body all cases share.
    Switch(Expr, Vec<(Option<Expr>, usize)>, Vec<Stmt>),
    Labeled(String, Box<Stmt>),
    Empty,
}

#[derive(Debug)]
pub struct Expr {
    pub line: u32,
    pub kind: E,
}

/// Binary operators. Each one maps to one bytecode instruction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Bin {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Exp,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    UShr,
    Eq,
    Ne,
    StrictEq,
    StrictNe,
    Lt,
    Le,
    Gt,
    Ge,
    InstanceOf,
    In,
}

/// `&&`, `||` and `??`, which may skip their right side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Logic {
    And,
    Or,
    Nullish,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unary {
    Neg,
    Plus,
    Not,
    BitNot,
    Typeof,
    Void,
}

/// How an assignment combines the old value with the new one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AssignOp {
    Plain,
    Op(Bin),
    Logic(Logic),
}

/// A property name in an object literal.
#[derive(Debug)]
pub enum Key {
    Name(Vec<u16>),
    Computed(Expr),
    Private(String),
}

/// One part of an object literal or pattern.
#[derive(Debug)]
pub enum Prop {
    Value(Key, Expr),
    Getter(Key, Expr),
    Setter(Key, Expr),
    /// `...value`
    Spread(Expr),
}

/// Expression kinds.
#[derive(Debug)]
pub enum E {
    Num(f64),
    /// A BigInt's digits.
    Big(String),
    Regex(String, String),
    Str(Vec<u16>),
    /// Template text pieces, with one expression between each pair.
    Template(Vec<Vec<u16>>, Vec<Expr>),
    Bool(bool),
    Null,
    This,
    Ident(String),
    /// `None` is a hole, as in `[1, , 3]`.
    Array(Vec<Option<Expr>>),
    Object(Vec<Prop>),
    Func(Arc<Function>),
    Class(Box<Class>),
    /// `...value` in a call or an array.
    Spread(Box<Expr>),
    /// The first, or the second if the first is undefined.
    Default(Box<Expr>, Box<Expr>),
    /// What was passed after the first so many parameters.
    Rest(u8),
    /// A template with a function before it: each piece as it is meant
    /// (if it reads) and as it is written.
    Tagged(Box<Expr>, Vec<(Option<Vec<u16>>, Vec<u16>)>, Vec<Expr>),
    /// `a?.b`: the whole chain, which gives undefined when a link in it
    /// is missing.
    Chain(Box<Expr>),
    /// A link of a chain: stops it when its value is null or undefined.
    Link(Box<Expr>),
    Delete(Box<Expr>),
    /// `yield value`, and `yield* value` with `true`.
    Yield(Option<Box<Expr>>, bool),
    Await(Box<Expr>),
    /// `super.name` or `super[key]`
    Super(Box<Key>),
    SuperCall(Vec<Expr>),
    /// `obj.#name`, and `#name in obj`
    Private(Box<Expr>, String),
    HasPrivate(String, Box<Expr>),
    Import(Box<Expr>),
    Unary(Unary, Box<Expr>),
    /// `++` (true) or `--` (false), prefix or not, on a target.
    Update {
        inc: bool,
        prefix: bool,
        target: Box<Expr>,
    },
    Binary(Bin, Box<Expr>, Box<Expr>),
    Logical(Logic, Box<Expr>, Box<Expr>),
    Assign(AssignOp, Box<Expr>, Box<Expr>),
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    New(Box<Expr>, Vec<Expr>),
    Member(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Seq(Vec<Expr>),
}

impl Expr {
    /// May this expression change a local variable while it runs? It can if
    /// it holds an assignment or `++`/`--`, or if other code can run in the
    /// middle of it.
    pub fn assigns(&self) -> bool {
        match &self.kind {
            E::Num(_) | E::Str(_) | E::Big(_) | E::Regex(..) | E::Bool(_) | E::Null | E::This => {
                false
            }
            E::Ident(_) | E::Func(_) | E::Rest(_) => false,
            E::Assign(..) | E::Update { .. } => true,
            E::Template(_, es) | E::Seq(es) => es.iter().any(Expr::assigns),
            E::Array(es) => es.iter().flatten().any(Expr::assigns),
            E::Object(ps) => ps.iter().any(|p| match p {
                Prop::Value(k, v) | Prop::Getter(k, v) | Prop::Setter(k, v) => {
                    v.assigns() || matches!(k, Key::Computed(e) if e.assigns())
                }
                Prop::Spread(v) => v.assigns(),
            }),
            E::Unary(_, a) | E::Member(a, _) | E::Private(a, _) | E::HasPrivate(_, a) => {
                a.assigns()
            }
            E::Spread(a) | E::Chain(a) | E::Link(a) | E::Delete(a) => a.assigns(),
            E::Binary(_, a, b) | E::Logical(_, a, b) | E::Index(a, b) | E::Default(a, b) => {
                a.assigns() || b.assigns()
            }
            E::Cond(a, b, c) => a.assigns() || b.assigns() || c.assigns(),
            E::Call(f, args) | E::New(f, args) => f.assigns() || args.iter().any(Expr::assigns),
            _ => true,
        }
    }
}
