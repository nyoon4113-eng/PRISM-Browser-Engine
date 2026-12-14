// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The syntax tree the parser builds and the compiler reads.
//!
//! Every statement and expression keeps its line number, so errors can
//! say where they happened.

use std::rc::Rc;

/// A function: its name, parameter names and body.
#[derive(Debug)]
pub struct Function {
    pub name: Option<String>,
    pub params: Vec<String>,
    pub body: Vec<Stmt>,
    pub arrow: bool,
    pub line: u32,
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

/// Statement kinds.
#[derive(Debug)]
pub enum S {
    Expr(Expr),
    Decl(DeclKind, Vec<(String, Option<Expr>)>),
    Func(Rc<Function>),
    Return(Option<Expr>),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    Block(Vec<Stmt>),
    While(Expr, Box<Stmt>),
    DoWhile(Box<Stmt>, Expr),
    For {
        init: Option<Box<Stmt>>,
        test: Option<Expr>,
        update: Option<Expr>,
        body: Box<Stmt>,
    },
    Break(Option<String>),
    Continue(Option<String>),
    Throw(Expr),
    Try {
        block: Vec<Stmt>,
        param: Option<String>,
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
}

/// Expression kinds.
#[derive(Debug)]
pub enum E {
    Num(f64),
    Str(Vec<u16>),
    /// Template text pieces, with one expression between each pair.
    Template(Vec<Vec<u16>>, Vec<Expr>),
    Bool(bool),
    Null,
    This,
    Ident(String),
    /// `None` is a hole, as in `[1, , 3]`.
    Array(Vec<Option<Expr>>),
    Object(Vec<(Key, Expr)>),
    Func(Rc<Function>),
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
    /// Does this expression contain an assignment or `++`/`--`? If not,
    /// it cannot change a local variable while it runs.
    pub fn assigns(&self) -> bool {
        match &self.kind {
            E::Assign(..) | E::Update { .. } => true,
            E::Template(_, es) | E::Seq(es) => es.iter().any(Expr::assigns),
            E::Array(es) => es.iter().flatten().any(Expr::assigns),
            E::Object(ps) => {
                ps.iter().any(|(k, v)| v.assigns() || matches!(k, Key::Computed(e) if e.assigns()))
            }
            E::Unary(_, a) | E::Member(a, _) => a.assigns(),
            E::Binary(_, a, b) | E::Logical(_, a, b) | E::Index(a, b) => a.assigns() || b.assigns(),
            E::Cond(a, b, c) => a.assigns() || b.assigns() || c.assigns(),
            E::Call(f, args) | E::New(f, args) => f.assigns() || args.iter().any(Expr::assigns),
            _ => false,
        }
    }
}
