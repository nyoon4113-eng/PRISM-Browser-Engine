// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The parser: a hand-written recursive-descent parser that builds the
//! syntax tree in [`crate::ast`].
//!
//! Binary operators use one precedence table instead of one function per
//! level. A pattern (`[a, b] = c`) is read as the expression it looks like,
//! as nothing says which it is until the `=` or `=>` after it.

use crate::ast::*;
use crate::lexer::{Lexer, SyntaxError, Tok};
use std::sync::Arc;

/// Words that can never be variable names.
const RESERVED: &[&str] = &[
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "import",
    "in",
    "instanceof",
    "new",
    "null",
    "return",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
];

/// Binary operators: token, operator, precedence (higher binds tighter).
const BINARY: &[(&str, Bin, u8)] = &[
    ("|", Bin::BitOr, 4),
    ("^", Bin::BitXor, 5),
    ("&", Bin::BitAnd, 6),
    ("==", Bin::Eq, 7),
    ("!=", Bin::Ne, 7),
    ("===", Bin::StrictEq, 7),
    ("!==", Bin::StrictNe, 7),
    ("<", Bin::Lt, 8),
    (">", Bin::Gt, 8),
    ("<=", Bin::Le, 8),
    (">=", Bin::Ge, 8),
    ("instanceof", Bin::InstanceOf, 8),
    ("in", Bin::In, 8),
    ("<<", Bin::Shl, 9),
    (">>", Bin::Shr, 9),
    (">>>", Bin::UShr, 9),
    ("+", Bin::Add, 10),
    ("-", Bin::Sub, 10),
    ("*", Bin::Mul, 11),
    ("/", Bin::Div, 11),
    ("%", Bin::Mod, 11),
    ("**", Bin::Exp, 12),
];
const LOGIC: &[(&str, Logic, u8)] =
    &[("??", Logic::Nullish, 1), ("||", Logic::Or, 2), ("&&", Logic::And, 3)];
const ASSIGN: &[(&str, AssignOp)] = &[
    ("=", AssignOp::Plain),
    ("+=", AssignOp::Op(Bin::Add)),
    ("-=", AssignOp::Op(Bin::Sub)),
    ("*=", AssignOp::Op(Bin::Mul)),
    ("/=", AssignOp::Op(Bin::Div)),
    ("%=", AssignOp::Op(Bin::Mod)),
    ("**=", AssignOp::Op(Bin::Exp)),
    ("<<=", AssignOp::Op(Bin::Shl)),
    (">>=", AssignOp::Op(Bin::Shr)),
    (">>>=", AssignOp::Op(Bin::UShr)),
    ("&=", AssignOp::Op(Bin::BitAnd)),
    ("|=", AssignOp::Op(Bin::BitOr)),
    ("^=", AssignOp::Op(Bin::BitXor)),
    ("&&=", AssignOp::Logic(Logic::And)),
    ("||=", AssignOp::Logic(Logic::Or)),
    ("??=", AssignOp::Logic(Logic::Nullish)),
];
const UNARY: &[(&str, Unary)] = &[
    ("-", Unary::Neg),
    ("+", Unary::Plus),
    ("!", Unary::Not),
    ("~", Unary::BitNot),
    ("typeof", Unary::Typeof),
    ("void", Unary::Void),
];

/// What a module asks of others and gives to them.
#[derive(Debug, Default)]
pub struct Module {
    /// What it does, as an async function. It takes `import.meta`, a function
    /// to say what it exports with, and each module it imports.
    pub function: Function,
    /// The other modules it names, in order.
    pub from: Vec<String>,
    /// Its names that stand for another module's: the name, which module of
    /// `from`, and what it is called there (`None` is the whole module).
    pub imports: Vec<(String, usize, Option<String>)>,
    /// What it gives: the outside name, and the name in here.
    pub exports: Vec<(String, String)>,
    /// `export * from`: which of `from`.
    pub stars: Vec<usize>,
}

/// Parses a whole script.
pub fn parse(source: &str) -> Result<Vec<Stmt>, SyntaxError> {
    let chars: Vec<char> = source.chars().collect();
    let mut p = Parser::new(&chars, source)?;
    p.ctx.strict = p.directive();
    let mut body = Vec::new();
    while p.tok != Tok::Eof {
        body.push(p.statement()?);
    }
    p.no_cover()?;
    Ok(body)
}

/// Parses a module.
pub fn parse_module(source: &str) -> Result<Module, SyntaxError> {
    let chars: Vec<char> = source.chars().collect();
    let mut p = Parser::new(&chars, source)?;
    p.ctx = Ctx { strict: true, is_async: true, ..Ctx::default() };
    p.module = Some(Module::default());
    let mut body = Vec::new();
    while p.tok != Tok::Eof {
        body.extend(p.module_item()?);
    }
    p.no_cover()?;
    let mut m = p.module.take().expect("a module");
    let ident = |n: &str| Expr { line: 1, kind: E::Ident(n.into()) };
    let getters = m.exports.iter().map(|(outside, local)| {
        let body = vec![Stmt { line: 1, kind: S::Return(Some(ident(local))) }];
        let f = Function { body, arrow: true, line: 1, strict: true, ..Function::default() };
        let f = Expr { line: 1, kind: E::Func(Arc::new(f)) };
        Prop::Value(Key::Name(outside.encode_utf16().collect()), f)
    });
    let getters = Expr { line: 1, kind: E::Object(getters.collect()) };
    let give = E::Call(Box::new(ident("%export")), vec![getters]);
    body.insert(0, Stmt { line: 1, kind: S::Expr(Expr { line: 1, kind: give }) });
    let mut params = vec!["%meta".to_owned(), "%export".to_owned()];
    params.extend((0..m.from.len()).map(|n| format!("%m{n}")));
    m.function = Function {
        params,
        body,
        line: 1,
        strict: true,
        kind: FnKind::Async,
        ..Function::default()
    };
    Ok(m)
}

/// Parses a function from its `(` on.
pub fn parse_function(source: &str) -> Result<Arc<Function>, SyntaxError> {
    let chars: Vec<char> = source.chars().collect();
    let mut p = Parser::new(&chars, source)?;
    let f = p.function_rest(Some("anonymous".into()), FnKind::Plain, 1)?;
    if p.tok != Tok::Eof {
        return p.err("unexpected text after the function");
    }
    Ok(Arc::new(f))
}

/// Calls inside the arguments of calls, `a(b(c(...)))`, hold a register for
/// each. Every so many, what is inside gets a function of its own.
const CALLS_IN_ONE: u32 = 32;

/// `x` as `(() => x)()`, which means the same unless `x` waits.
fn apart(x: Expr) -> Expr {
    let line = x.line;
    if !matches!(x.kind, E::Call(..)) {
        return x;
    }
    let body = vec![Stmt { line, kind: S::Return(Some(x)) }];
    let f = Function { body, arrow: true, line, ..Function::default() };
    let f = Expr { line, kind: E::Func(Arc::new(f)) };
    Expr { line, kind: E::Call(Box::new(f), Vec::new()) }
}

/// What the code being read is inside of.
#[derive(Clone, Copy, Default)]
struct Ctx {
    in_function: bool,
    is_async: bool,
    is_generator: bool,
    strict: bool,
    /// `this` is a variable that `super()` sets.
    derived: bool,
    /// Seen so far: `arguments`, and `new.target` or `super()`.
    args: bool,
    new_target: bool,
}

impl<'a> Parser<'a> {
    fn text(&self, from: usize) -> Option<Text> {
        Some(Text { source: self.source.clone(), from, to: self.done })
    }

    fn new(chars: &'a [char], source: &str) -> R<Parser<'a>> {
        let mut p = Parser {
            lx: Lexer::new(chars),
            tok: Tok::Eof,
            line: 1,
            col: 1,
            nl: false,
            ctx: Ctx::default(),
            no_in: false,
            bare_logic: None,
            calls: 0,
            waits: 0,
            done: 0,
            begins: 0,
            source: source.into(),
            depth: 0,
            cover: None,
            module: None,
            private: Vec::new(),
        };
        p.advance()?;
        Ok(p)
    }
}

struct Parser<'a> {
    lx: Lexer<'a>,
    tok: Tok,
    line: u32,
    col: u32,
    nl: bool,
    ctx: Ctx,
    /// True while parsing a `for` loop's first part, where `in` is not
    /// an operator.
    no_in: bool,
    /// How deeply statements and expressions are nested right now.
    depth: u32,
    /// The `&&`, `||` or `??` that the last [`Parser::binary`] built its
    /// result with, outside parentheses (`??` may not mix with the others).
    bare_logic: Option<Logic>,
    /// How many calls' arguments this is in, and how many times something
    /// waited (`await`, `yield`) so far.
    calls: u32,
    waits: u32,
    /// Where the last token that was used up ends, and where the
    /// expression being read begins.
    done: usize,
    begins: usize,
    source: Arc<str>,
    /// Where a `{ a = 1 }` was read, which only a pattern may hold.
    cover: Option<(u32, u32)>,
    module: Option<Module>,
    /// The private names of the classes around this code.
    private: Vec<Vec<String>>,
}

/// The deepest nesting the parser accepts. Deeper code would use up the
/// Rust stack in the parser and the compiler.
const MAX_NESTING: u32 = 500;

type R<T> = Result<T, SyntaxError>;

impl Parser<'_> {
    fn advance(&mut self) -> R<Tok> {
        self.done = self.lx.pos;
        let next = self.lx.token()?;
        self.line = self.lx.tok_line;
        self.col = self.lx.tok_col;
        self.nl = self.lx.newline_before;
        Ok(std::mem::replace(&mut self.tok, next))
    }

    fn err<T>(&self, msg: impl Into<String>) -> R<T> {
        Err(SyntaxError { message: msg.into(), line: self.line, col: self.col })
    }

    fn is(&self, p: &str) -> bool {
        matches!(&self.tok, Tok::Punct(q) if *q == p)
            || matches!(&self.tok, Tok::Name(n, false) if n == p)
    }

    fn eat(&mut self, p: &str) -> R<bool> {
        if self.is(p) {
            self.advance()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn expect(&mut self, p: &str) -> R<()> {
        if self.eat(p)? {
            Ok(())
        } else {
            self.err(format!("expected '{p}' but found {}", self.describe()))
        }
    }

    fn describe(&self) -> String {
        match &self.tok {
            Tok::Num(n) => format!("number {n}"),
            Tok::Big(n) => format!("number {n}n"),
            Tok::Regex(..) => "a regular expression".into(),
            Tok::Private(n) => format!("'#{n}'"),
            Tok::Str(_) => "a string".into(),
            Tok::Name(n, _) => format!("'{n}'"),
            Tok::Punct(p) => format!("'{p}'"),
            Tok::Template { .. } => "a template".into(),
            Tok::Eof => "the end of the script".into(),
        }
    }

    /// Looks at the token after the current one.
    fn peek(&self) -> Tok {
        self.lx.clone().token().unwrap_or(Tok::Eof)
    }

    /// Ends a statement: a `;`, or a place where one may be left out.
    fn semicolon(&mut self) -> R<()> {
        if self.eat(";")? || self.is("}") || self.tok == Tok::Eof || self.nl {
            Ok(())
        } else {
            self.err(format!("expected ';' but found {}", self.describe()))
        }
    }

    /// Reads a name that can be bound (a variable or parameter name).
    fn binding_name(&mut self) -> R<String> {
        match &self.tok {
            Tok::Name(n, _) if !RESERVED.contains(&n.as_str()) => {
                let n = n.clone();
                if n == "let" {
                    return self.err(format!("'{n}' cannot be a name here"));
                }
                self.advance()?;
                Ok(n)
            }
            _ => self.err(format!("expected a name but found {}", self.describe())),
        }
    }

    /// Runs `f` one nesting level deeper.
    fn nest<T>(&mut self, f: fn(&mut Self) -> R<T>) -> R<T> {
        if self.depth == MAX_NESTING {
            return self.err("the code is nested too deeply");
        }
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        r
    }

    fn statement(&mut self) -> R<Stmt> {
        self.nest(Self::statement_inner)
    }

    fn statement_inner(&mut self) -> R<Stmt> {
        let line = self.line;
        let kind = self.statement_kind()?;
        Ok(Stmt { line, kind })
    }

    /// The body of `if`, a loop or a label: one statement, which may not
    /// be `let` or `const`. Functions are allowed only after `if` and labels
    /// (an old sloppy-mode rule), and never with a label after `if`.
    fn sub_statement(&mut self, allow_fn: bool) -> R<Stmt> {
        let (line, col) = (self.line, self.col);
        let s = self.statement()?;
        let mut inner = &s.kind;
        let labeled = matches!(inner, S::Labeled(..));
        while let S::Labeled(_, b) = inner {
            inner = &b.kind;
        }
        let bad = match inner {
            S::Decl(k, _) => *k != DeclKind::Var,
            S::Class(_) => true,
            S::Func(_) => !allow_fn || labeled,
            _ => false,
        };
        if bad {
            let message = "a declaration can't be the body of a statement".into();
            return Err(SyntaxError { message, line, col });
        }
        Ok(s)
    }

    fn block(&mut self) -> R<Vec<Stmt>> {
        self.expect("{")?;
        let mut body = Vec::new();
        while !self.eat("}")? {
            if self.tok == Tok::Eof {
                return self.err("missing '}'");
            }
            body.push(self.statement()?);
        }
        Ok(body)
    }

    fn statement_kind(&mut self) -> R<S> {
        let word = match &self.tok {
            Tok::Name(n, false) => n.clone(),
            Tok::Punct("{") => return Ok(S::Block(self.block()?)),
            Tok::Punct(";") => {
                self.advance()?;
                return Ok(S::Empty);
            }
            _ => String::new(),
        };
        match word.as_str() {
            "var" | "const" => self.declaration(),
            "let" if matches!(self.peek(), Tok::Name(..) | Tok::Punct("[") | Tok::Punct("{")) => {
                self.declaration()
            }
            "function" => {
                let line = self.line;
                self.advance()?;
                Ok(S::Func(self.function(true, false, line)?))
            }
            "async" if self.peek_is("function") => {
                let line = self.line;
                self.advance()?;
                self.advance()?;
                Ok(S::Func(self.function(true, true, line)?))
            }
            "class" => {
                let line = self.line;
                self.advance()?;
                Ok(S::Class(self.class(true, line)?))
            }
            "debugger" => {
                self.advance()?;
                self.semicolon()?;
                Ok(S::Empty)
            }
            "if" => {
                self.advance()?;
                let test = self.paren_expr()?;
                let then = Box::new(self.sub_statement(true)?);
                let other = if self.eat("else")? {
                    Some(Box::new(self.sub_statement(true)?))
                } else {
                    None
                };
                Ok(S::If(test, then, other))
            }
            "while" => {
                self.advance()?;
                let test = self.paren_expr()?;
                Ok(S::While(test, Box::new(self.sub_statement(false)?)))
            }
            "do" => {
                self.advance()?;
                let body = Box::new(self.sub_statement(false)?);
                self.expect("while")?;
                let test = self.paren_expr()?;
                self.eat(";")?;
                Ok(S::DoWhile(body, test))
            }
            "for" => self.for_loop(),
            "return" => {
                if !self.ctx.in_function {
                    return self.err("'return' outside a function");
                }
                self.advance()?;
                let value = if self.is(";") || self.is("}") || self.nl || self.tok == Tok::Eof {
                    None
                } else {
                    Some(self.expression()?)
                };
                self.semicolon()?;
                Ok(S::Return(value))
            }
            "break" | "continue" => {
                self.advance()?;
                let label = match &self.tok {
                    Tok::Name(n, _) if !self.nl && !RESERVED.contains(&n.as_str()) => {
                        Some(self.binding_name()?)
                    }
                    _ => None,
                };
                self.semicolon()?;
                Ok(if word == "break" { S::Break(label) } else { S::Continue(label) })
            }
            "throw" => {
                self.advance()?;
                if self.nl {
                    return self.err("line break after 'throw'");
                }
                let e = self.expression()?;
                self.semicolon()?;
                Ok(S::Throw(e))
            }
            "try" => self.try_statement(),
            "switch" => self.switch(),
            "with" => {
                if self.ctx.strict {
                    return self.err("'with' is not allowed in strict code");
                }
                let line = self.line;
                self.advance()?;
                self.expect("(")?;
                let object = self.expression()?;
                self.expect(")")?;
                let name = format!("%with{}", self.done);
                let body = Box::new(self.statement()?);
                let hidden = Expr { line, kind: E::Ident(name.clone()) };
                let keep = S::Decl(DeclKind::Const, vec![(hidden, Some(object))]);
                let with = S::With(name, body);
                Ok(S::Block(vec![Stmt { line, kind: keep }, Stmt { line, kind: with }]))
            }
            _ => {
                let e = self.expression()?;
                if let (E::Ident(name), true) = (&e.kind, self.is(":")) {
                    let name = name.clone();
                    self.advance()?;
                    let body = self.statement()?;
                    if matches!(body.kind, S::Decl(DeclKind::Let | DeclKind::Const, _)) {
                        return self.err("a declaration can't be the body of a label");
                    }
                    return Ok(S::Labeled(name, Box::new(body)));
                }
                self.semicolon()?;
                Ok(S::Expr(e))
            }
        }
    }

    fn declaration(&mut self) -> R<S> {
        let kind = match self.advance()? {
            Tok::Name(n, _) if n == "var" => DeclKind::Var,
            Tok::Name(n, _) if n == "let" => DeclKind::Let,
            _ => DeclKind::Const,
        };
        let mut list = Vec::new();
        loop {
            let target = self.binding()?;
            let init = if self.eat("=")? { Some(self.assign()?) } else { None };
            if init.is_none() && !self.no_in {
                if kind == DeclKind::Const {
                    return self.err("missing value in const declaration");
                }
                if !matches!(target.kind, E::Ident(_)) {
                    return self.err("missing value to take apart");
                }
            }
            list.push((target, init));
            if !self.eat(",")? {
                break;
            }
        }
        if !self.no_in {
            self.semicolon()?;
        }
        Ok(S::Decl(kind, list))
    }

    /// What a declaration, parameter or `catch` names: a name or a pattern.
    fn binding(&mut self) -> R<Expr> {
        let line = self.line;
        if self.is("[") || self.is("{") {
            let e = self.primary()?;
            self.cover = None;
            self.check_pattern(&e, true)?;
            return Ok(e);
        }
        Ok(Expr { line, kind: E::Ident(self.binding_name()?) })
    }

    /// Whether `e` can be assigned to. With `names`, it may hold only names
    /// and patterns of names.
    fn check_pattern(&self, e: &Expr, names: bool) -> R<()> {
        match &e.kind {
            E::Array(items) => items.iter().flatten().try_for_each(|x| match &x.kind {
                E::Spread(x) => self.check_pattern(x, names),
                _ => self.check_pattern(x, names),
            }),
            E::Object(props) => props.iter().try_for_each(|p| match p {
                Prop::Value(_, v) | Prop::Spread(v) => self.check_pattern(v, names),
                _ => self.err("invalid pattern"),
            }),
            E::Assign(AssignOp::Plain, t, _) => self.check_pattern(t, names),
            E::Ident(n) if names && RESERVED.contains(&n.as_str()) => {
                self.err(format!("'{n}' cannot be a name here"))
            }
            _ if names && !matches!(e.kind, E::Ident(_)) => self.err("expected a name"),
            _ => self.check_target(e),
        }
    }

    /// Fails if a `{ a = 1 }` was not part of a pattern after all.
    fn no_cover(&mut self) -> R<()> {
        match self.cover.take() {
            None => Ok(()),
            Some((line, col)) => Err(SyntaxError { message: "unexpected '='".into(), line, col }),
        }
    }

    /// Does the block that starts here begin with `"use strict"`?
    fn directive(&self) -> bool {
        self.ctx.strict
            || matches!(&self.tok, Tok::Str(s) if *s == "use strict".encode_utf16().collect::<Vec<_>>())
    }

    fn peek_is(&self, word: &str) -> bool {
        let mut lx = self.lx.clone();
        let next = lx.token();
        !lx.newline_before && matches!(next, Ok(Tok::Name(n, false)) if n == word)
    }

    fn paren_expr(&mut self) -> R<Expr> {
        self.expect("(")?;
        let e = self.expression()?;
        self.expect(")")?;
        Ok(e)
    }

    fn for_loop(&mut self) -> R<S> {
        self.advance()?;
        let each = if self.is("await") && self.ctx.is_async {
            self.advance()?;
            Each::AwaitOf
        } else {
            Each::Of
        };
        self.expect("(")?;
        self.no_in = true;
        let line = self.line;
        let init = if self.is(";") {
            None
        } else if self.is("var")
            || self.is("const")
            || (self.is("let")
                && matches!(self.peek(), Tok::Name(..) | Tok::Punct("[") | Tok::Punct("{")))
        {
            Some(Box::new(Stmt { line, kind: self.declaration()? }))
        } else {
            Some(Box::new(Stmt { line, kind: S::Expr(self.expression()?) }))
        };
        self.no_in = false;
        if self.is("in") || self.is("of") {
            let how = if self.is("in") { Each::In } else { each };
            self.advance()?;
            let (kind, target) = match init.map(|s| s.kind) {
                Some(S::Decl(kind, mut list)) if list.len() == 1 => {
                    let (target, value) = list.pop().expect("one");
                    if value.is_some() {
                        return self.err("a loop variable cannot have a value here");
                    }
                    (Some(kind), target)
                }
                Some(S::Expr(e)) => {
                    self.cover = None;
                    self.check_pattern(&e, false)?;
                    (None, e)
                }
                _ => return self.err("only one variable can be declared here"),
            };
            let value = if how == Each::In { self.expression()? } else { self.assign()? };
            self.expect(")")?;
            let body = Box::new(self.sub_statement(false)?);
            return Ok(S::ForEach { how, kind, target, value, body });
        }
        if let Some(Stmt { kind: S::Decl(kind, list), .. }) = init.as_deref()
            && list.iter().any(|(t, v)| {
                v.is_none() && (*kind == DeclKind::Const || !matches!(t.kind, E::Ident(_)))
            })
        {
            return self.err("missing value in const declaration");
        }
        self.expect(";")?;
        let test = if self.is(";") { None } else { Some(self.expression()?) };
        self.expect(";")?;
        let update = if self.is(")") { None } else { Some(self.expression()?) };
        self.expect(")")?;
        Ok(S::For { init, test, update, body: Box::new(self.sub_statement(false)?) })
    }

    fn try_statement(&mut self) -> R<S> {
        self.advance()?;
        let block = self.block()?;
        let (mut param, mut catch, mut finally) = (None, None, None);
        if self.eat("catch")? {
            if self.eat("(")? {
                param = Some(self.binding()?);
                self.expect(")")?;
            }
            catch = Some(self.block()?);
        }
        if self.eat("finally")? {
            finally = Some(self.block()?);
        }
        if catch.is_none() && finally.is_none() {
            return self.err("'try' needs 'catch' or 'finally'");
        }
        Ok(S::Try { block, param, catch, finally })
    }

    fn switch(&mut self) -> R<S> {
        self.advance()?;
        let value = self.paren_expr()?;
        self.expect("{")?;
        let (mut cases, mut body) = (Vec::new(), Vec::new());
        let mut has_default = false;
        while !self.eat("}")? {
            let test = if self.eat("default")? {
                if std::mem::replace(&mut has_default, true) {
                    return self.err("more than one 'default' in a switch");
                }
                None
            } else {
                self.expect("case")?;
                Some(self.expression()?)
            };
            self.expect(":")?;
            cases.push((test, body.len()));
            while !self.is("case") && !self.is("default") && !self.is("}") {
                if self.tok == Tok::Eof {
                    return self.err("missing '}'");
                }
                body.push(self.statement()?);
            }
        }
        Ok(S::Switch(value, cases, body))
    }

    /// Parses a function after the `function` keyword (and `async` before
    /// it).
    fn function(&mut self, needs_name: bool, is_async: bool, line: u32) -> R<Arc<Function>> {
        let kind = fn_kind(is_async, self.eat("*")?);
        let name = if matches!(self.tok, Tok::Name(..)) && !self.is("(") {
            Some(self.binding_name()?)
        } else if needs_name {
            return self.err("a function statement needs a name");
        } else {
            None
        };
        Ok(Arc::new(self.function_rest(name, kind, line)?))
    }

    /// Parses a function from its `(` on.
    fn function_rest(&mut self, name: Option<String>, kind: FnKind, line: u32) -> R<Function> {
        let outer = self.ctx;
        self.ctx = Ctx {
            is_async: matches!(kind, FnKind::Async | FnKind::AsyncGenerator),
            is_generator: matches!(kind, FnKind::Generator | FnKind::AsyncGenerator),
            strict: outer.strict,
            derived: outer.derived && name.as_deref() == Some("constructor"),
            ..Ctx::default()
        };
        let from = self.lx.tok_at;
        self.expect("(")?;
        let no_in = std::mem::replace(&mut self.no_in, false);
        let mut params = Vec::new();
        while !self.eat(")")? {
            let line = self.line;
            if self.eat("...")? {
                let target = self.binding()?;
                params.push(Expr { line, kind: E::Spread(Box::new(target)) });
                self.expect(")")?;
                break;
            }
            let target = self.binding()?;
            params.push(self.with_default(target)?);
            if !self.is(")") {
                self.expect(",")?;
            }
        }
        self.no_in = no_in;
        let mut f = self.take_params(params)?;
        self.body_into(&mut f)?;
        (f.name, f.kind, f.line) = (name, kind, line);
        f.text = self.text(from);
        (f.strict, f.args, f.new_target) = (self.ctx.strict, self.ctx.args, self.ctx.new_target);
        self.ctx = outer;
        Ok(f)
    }

    /// `target`, or `target = value` if that is what follows.
    fn with_default(&mut self, target: Expr) -> R<Expr> {
        if !self.eat("=")? {
            return Ok(target);
        }
        let value = Box::new(self.assign()?);
        let line = target.line;
        Ok(Expr { line, kind: E::Assign(AssignOp::Plain, Box::new(target), value) })
    }

    /// A function with these parameters. Those that are more than a name
    /// are taken apart at the start of its body.
    fn take_params(&mut self, list: Vec<Expr>) -> R<Function> {
        let mut f = Function { length: list.len().min(255) as u8, ..Function::default() };
        let short = |f: &mut Function, n: usize| f.length = f.length.min(n as u8);
        let simple = list.iter().all(|p| matches!(p.kind, E::Ident(_)));
        for p in list {
            let (line, n) = (p.line, f.params.len());
            let hidden = format!("%{n}");
            let given = || Box::new(Expr { line, kind: E::Ident(format!("%{n}")) });
            let (target, value) = match p.kind {
                E::Ident(name) if simple || !f.params.contains(&name) => {
                    f.params.push(name);
                    continue;
                }
                E::Spread(target) => {
                    short(&mut f, n);
                    f.rest = true;
                    self.ctx.args = true;
                    (*target, Expr { line, kind: E::Rest(n.min(255) as u8) })
                }
                E::Assign(AssignOp::Plain, target, value) => {
                    short(&mut f, n);
                    f.params.push(hidden);
                    (*target, Expr { line, kind: E::Default(given(), value) })
                }
                kind => {
                    f.params.push(hidden);
                    (Expr { line, kind }, *given())
                }
            };
            let decl = S::Decl(DeclKind::Var, vec![(target, Some(value))]);
            f.body.push(Stmt { line, kind: decl });
        }
        Ok(f)
    }

    /// Reads a function's body after what `f` has.
    fn body_into(&mut self, f: &mut Function) -> R<()> {
        self.ctx.in_function = true;
        let outer_in = std::mem::replace(&mut self.no_in, false);
        self.expect("{")?;
        self.ctx.strict = self.directive();
        while !self.is("}") {
            if self.tok == Tok::Eof {
                return self.err("missing '}'");
            }
            f.body.push(self.statement()?);
        }
        self.no_in = outer_in;
        self.no_cover()?;
        self.advance()?;
        Ok(())
    }

    /// Parses an arrow function's body after `=>`.
    fn arrow(&mut self, params: Vec<Expr>, is_async: bool, line: u32) -> R<Expr> {
        if self.nl {
            return self.err("line break before '=>'");
        }
        self.expect("=>")?;
        self.cover = None;
        for p in &params {
            match &p.kind {
                E::Spread(p) => self.check_pattern(p, true)?,
                _ => self.check_pattern(p, true)?,
            }
        }
        let outer = self.ctx;
        self.ctx.is_async = is_async;
        self.ctx.is_generator = false;
        // Its own rest parameter needs no `arguments` of the function around.
        self.ctx.args = false;
        let mut f = self.take_params(params)?;
        let rest = std::mem::take(&mut self.ctx.args);
        if self.is("{") {
            self.body_into(&mut f)?;
        } else {
            self.ctx.in_function = true;
            let e = self.assign()?;
            f.body.push(Stmt { line: e.line, kind: S::Return(Some(e)) });
        }
        (f.arrow, f.line) = (true, line);
        f.text = self.text(self.begins);
        f.kind = if is_async { FnKind::Async } else { FnKind::Plain };
        f.strict = self.ctx.strict;
        f.args = rest;
        // What it mentions belongs to the function around it.
        let (args, new_target) = (self.ctx.args, self.ctx.new_target);
        self.ctx = outer;
        self.ctx.args |= args;
        self.ctx.new_target |= new_target;
        Ok(Expr { line, kind: E::Func(Arc::new(f)) })
    }

    // ----- classes -----

    fn class(&mut self, needs_name: bool, line: u32) -> R<Class> {
        let strict = std::mem::replace(&mut self.ctx.strict, true);
        let from = self.lx.tok_at;
        let name = match &self.tok {
            Tok::Name(n, _) if n != "extends" => Some(self.binding_name()?),
            _ if needs_name => return self.err("a class statement needs a name"),
            _ => None,
        };
        let parent = if self.eat("extends")? { Some(self.postfix()?) } else { None };
        self.expect("{")?;
        self.private.push(Vec::new());
        let (mut constructor, mut members) = (None, Vec::new());
        while !self.is("}") {
            if self.eat(";")? {
                continue;
            }
            if self.tok == Tok::Eof {
                return self.err("missing '}'");
            }
            let m = self.member(parent.is_some())?;
            let is_constructor = !m.fixed
                && matches!(&m.key, Key::Name(k) if String::from_utf16_lossy(k) == "constructor");
            match m.what {
                Part::Method(Expr { kind: E::Func(f), .. }) if is_constructor => {
                    let mut f = Arc::try_unwrap(f).expect("just made");
                    (f.name, f.method, f.class) = (name.clone(), false, true);
                    f.derived = parent.is_some();
                    constructor = Some(f);
                }
                _ => members.push(m),
            }
        }
        self.advance()?;
        self.ctx.strict = strict;
        let constructor = match constructor {
            Some(f) => f,
            None => self.plain_constructor(name.clone(), parent.is_some(), line),
        };
        let mut constructor = constructor;
        constructor.text = self.text(from);
        let private = self.private.pop().expect("this class");
        Ok(Class { name, parent, constructor: Arc::new(constructor), members, private })
    }

    /// The constructor of a class that has none: with a parent it passes
    /// everything on.
    fn plain_constructor(&self, name: Option<String>, derived: bool, line: u32) -> Function {
        let rest = Expr { line, kind: E::Rest(0) };
        let call = E::SuperCall(vec![Expr { line, kind: E::Spread(Box::new(rest)) }]);
        let body = derived.then_some(Stmt { line, kind: S::Expr(Expr { line, kind: call }) });
        Function {
            name,
            body: body.into_iter().collect(),
            line,
            class: true,
            derived,
            strict: true,
            args: derived,
            new_target: derived,
            ..Function::default()
        }
    }

    fn member(&mut self, derived: bool) -> R<Member> {
        let line = self.line;
        // A word is only special when something that can be a name follows.
        let special = |p: &Self| !["(", "=", ";", "}"].iter().any(|t| p.is(t)) && p.tok != Tok::Eof;
        let mut fixed = false;
        let mut word = None;
        if self.is("static") {
            self.advance()?;
            match special(self) {
                true => fixed = true,
                false => word = Some("static"),
            }
            if fixed && self.is("{") {
                let mut f = Function { method: true, line, strict: true, ..Function::default() };
                let outer =
                    std::mem::replace(&mut self.ctx, Ctx { strict: true, ..Ctx::default() });
                self.body_into(&mut f)?;
                self.ctx = outer;
                let f = Expr { line, kind: E::Func(Arc::new(f)) };
                let key = Key::Name(Vec::new());
                return Ok(Member { key, fixed, what: Part::Block(f) });
            }
        }
        let mut is_async = false;
        if word.is_none() && self.is("async") {
            self.advance()?;
            match special(self) && !self.nl {
                true => is_async = true,
                false => word = Some("async"),
            }
        }
        let star = word.is_none() && self.eat("*")?;
        let mut accessor = None;
        if word.is_none() && !star && !is_async && (self.is("get") || self.is("set")) {
            let get = self.is("get");
            self.advance()?;
            match special(self) {
                true => accessor = Some(get),
                false => word = Some(if get { "get" } else { "set" }),
            }
        }
        let key = match word {
            Some(w) => Key::Name(w.encode_utf16().collect()),
            None => self.key()?,
        };
        if let Key::Private(n) = &key {
            self.private.last_mut().expect("a class").push(n.clone());
        }
        if !self.is("(") {
            // A field. Its value is worked out for each new object, with
            // `this` being that object: a small method.
            let value = if self.eat("=")? {
                let outer =
                    std::mem::replace(&mut self.ctx, Ctx { strict: true, ..Ctx::default() });
                let e = self.assign()?;
                self.ctx = outer;
                Some(e)
            } else {
                None
            };
            self.semicolon()?;
            return Ok(Member { key, fixed, what: Part::Field(value) });
        }
        let kind = fn_kind(is_async, star);
        let name = match &key {
            Key::Name(k) => String::from_utf16_lossy(k),
            Key::Private(n) => format!("#{n}"),
            Key::Computed(_) => String::new(),
        };
        let outer = std::mem::replace(&mut self.ctx.derived, derived && !fixed);
        let f = self.method(&name, kind, line)?;
        self.ctx.derived = outer;
        let what = match accessor {
            None => Part::Method(f),
            Some(true) => Part::Getter(f),
            Some(false) => Part::Setter(f),
        };
        Ok(Member { key, fixed, what })
    }

    /// A method from its `(` on.
    fn method(&mut self, name: &str, kind: FnKind, line: u32) -> R<Expr> {
        let mut f = self.function_rest(Some(name.to_owned()), kind, line)?;
        f.method = true;
        // Unlike `function f() {}`, its name is no variable in it.
        f.name = None;
        Ok(Expr { line, kind: E::Func(Arc::new(f)) })
    }

    /// The name of a property or member.
    fn key(&mut self) -> R<Key> {
        Ok(match self.advance()? {
            Tok::Name(n, _) => Key::Name(n.encode_utf16().collect()),
            Tok::Str(s) => Key::Name(s),
            Tok::Num(n) => Key::Name(crate::convert::num_to_string(n).encode_utf16().collect()),
            Tok::Big(n) => Key::Name(n.encode_utf16().collect()),
            Tok::Private(n) if !self.private.is_empty() => Key::Private(n),
            Tok::Punct("[") => {
                let no_in = std::mem::replace(&mut self.no_in, false);
                let k = self.assign()?;
                self.no_in = no_in;
                self.expect("]")?;
                Key::Computed(k)
            }
            _ => return self.err("expected a property name"),
        })
    }

    // ----- modules -----

    /// One statement of a module, or `None` for an `import` or an `export`
    /// that only names things.
    fn module_item(&mut self) -> R<Option<Stmt>> {
        let line = self.line;
        if self.is("import") && !matches!(self.peek(), Tok::Punct("(" | ".")) {
            self.advance()?;
            self.import_item()?;
            return Ok(None);
        }
        if !self.is("export") {
            return self.statement().map(Some);
        }
        self.advance()?;
        if self.eat("default")? {
            let local = "*default*".to_owned();
            self.give("default", &local);
            let is_async = self.is("async") && self.peek_is("function");
            if is_async {
                self.advance()?;
            }
            // A function or class here is a declaration, with or without a name.
            let e = if self.eat("function")? {
                let f = self.function(false, is_async, line)?;
                if let Some(n) = &f.name {
                    let n = n.clone();
                    self.module.as_mut().expect("a module").exports.pop();
                    self.give("default", &n);
                    return Ok(Some(Stmt { line, kind: S::Func(f) }));
                }
                Expr { line, kind: E::Func(f) }
            } else if self.eat("class")? {
                let c = self.class(false, line)?;
                if let Some(n) = &c.name {
                    let n = n.clone();
                    self.module.as_mut().expect("a module").exports.pop();
                    self.give("default", &n);
                    return Ok(Some(Stmt { line, kind: S::Class(c) }));
                }
                Expr { line, kind: E::Class(Box::new(c)) }
            } else {
                let e = self.assign()?;
                self.semicolon()?;
                e
            };
            let target = Expr { line, kind: E::Ident(local) };
            return Ok(Some(Stmt {
                line,
                kind: S::Decl(DeclKind::Const, vec![(target, Some(e))]),
            }));
        }
        if self.eat("*")? {
            let name = if self.eat("as")? { Some(self.outside_name()?) } else { None };
            let n = self.source_clause()?;
            let m = self.module.as_mut().expect("a module");
            match name {
                None => m.stars.push(n),
                Some(name) => {
                    let local = format!("*{name}*{n}");
                    m.imports.push((local.clone(), n, None));
                    m.exports.push((name, local));
                }
            }
            return Ok(None);
        }
        if self.eat("{")? {
            let mut list = Vec::new();
            while !self.eat("}")? {
                let local = self.outside_name()?;
                let outside = if self.eat("as")? { self.outside_name()? } else { local.clone() };
                list.push((outside, local));
                if !self.is("}") {
                    self.expect(",")?;
                }
            }
            if self.is("from") {
                let n = self.source_clause()?;
                let m = self.module.as_mut().expect("a module");
                for (outside, there) in list {
                    let local = format!("*{outside}*{n}");
                    m.imports.push((local.clone(), n, Some(there)));
                    m.exports.push((outside, local));
                }
            } else {
                self.semicolon()?;
                self.module.as_mut().expect("a module").exports.extend(list);
            }
            return Ok(None);
        }
        let s = self.statement()?;
        let mut names = Vec::new();
        match &s.kind {
            S::Decl(_, list) => list.iter().for_each(|(t, _)| pattern_names(t, &mut names)),
            S::Func(f) => names.extend(f.name.clone()),
            S::Class(c) => names.extend(c.name.clone()),
            _ => return self.err("nothing to export here"),
        }
        for n in names {
            self.give(&n, &n);
        }
        Ok(Some(s))
    }

    fn give(&mut self, outside: &str, local: &str) {
        let m = self.module.as_mut().expect("a module");
        m.exports.push((outside.to_owned(), local.to_owned()));
    }

    /// A name in `{ }` of an import or export, where any word may stand.
    fn outside_name(&mut self) -> R<String> {
        match self.advance()? {
            Tok::Name(n, _) => Ok(n),
            Tok::Str(s) => Ok(String::from_utf16_lossy(&s)),
            _ => self.err("expected a name"),
        }
    }

    /// `from "address"`: its place in the list of modules asked for.
    fn source_clause(&mut self) -> R<usize> {
        self.expect("from")?;
        self.address()
    }

    fn address(&mut self) -> R<usize> {
        let Tok::Str(s) = self.advance()? else { return self.err("expected a module's address") };
        if self.eat("with")? || (self.is("assert") && !self.nl && self.eat("assert")?) {
            self.primary()?;
        }
        self.semicolon()?;
        let from = &mut self.module.as_mut().expect("a module").from;
        let name = String::from_utf16_lossy(&s);
        Ok(from.iter().position(|f| *f == name).unwrap_or_else(|| {
            from.push(name);
            from.len() - 1
        }))
    }

    fn import_item(&mut self) -> R<()> {
        if matches!(self.tok, Tok::Str(_)) {
            return self.address().map(|_| ());
        }
        let mut list = Vec::new();
        if matches!(self.tok, Tok::Name(..)) {
            list.push((self.binding_name()?, Some("default".to_owned())));
            self.eat(",")?;
        }
        if self.eat("*")? {
            self.expect("as")?;
            list.push((self.binding_name()?, None));
        } else if self.eat("{")? {
            while !self.eat("}")? {
                let there = self.outside_name()?;
                let local = if self.eat("as")? { self.binding_name()? } else { there.clone() };
                list.push((local, Some(there)));
                if !self.is("}") {
                    self.expect(",")?;
                }
            }
        }
        let n = self.source_clause()?;
        let m = self.module.as_mut().expect("a module");
        m.imports.extend(list.into_iter().map(|(local, there)| (local, n, there)));
        Ok(())
    }

    pub fn expression(&mut self) -> R<Expr> {
        let first = self.assign()?;
        if !self.is(",") {
            return Ok(first);
        }
        let line = first.line;
        let mut list = vec![first];
        while self.eat(",")? {
            list.push(self.assign()?);
        }
        Ok(Expr { line, kind: E::Seq(list) })
    }

    fn assign(&mut self) -> R<Expr> {
        let around = std::mem::replace(&mut self.begins, self.lx.tok_at);
        let read = self.nest(Self::assign_inner);
        self.begins = around;
        read
    }

    fn assign_inner(&mut self) -> R<Expr> {
        let line = self.line;
        if self.is("yield") && self.ctx.is_generator {
            self.advance()?;
            let done = [")", "]", "}", ",", ";", ":", "in", "of"].iter().any(|t| self.is(t));
            if self.nl || done || self.tok == Tok::Eof {
                self.waits += 1;
                return Ok(Expr { line, kind: E::Yield(None, false) });
            }
            let all = self.eat("*")?;
            let value = Box::new(self.assign()?);
            self.waits += 1;
            return Ok(Expr { line, kind: E::Yield(Some(value), all) });
        }
        // `async x => ...`; with parentheses it first looks like a call.
        if self.is("async") {
            let mut lx = self.lx.clone();
            let next = lx.token();
            if let (false, Ok(Tok::Name(n, _))) = (lx.newline_before, next)
                && matches!(lx.token(), Ok(Tok::Punct("=>")))
            {
                self.advance()?;
                self.advance()?;
                return self.arrow(vec![Expr { line, kind: E::Ident(n) }], true, line);
            }
        }
        let was = self.cover.take();
        let target = self.conditional()?;
        let op = match &self.tok {
            Tok::Punct(p) => ASSIGN.iter().find(|(s, _)| s == p).map(|&(_, op)| op),
            _ => None,
        };
        let Some(op) = op else {
            self.cover = was.or(self.cover);
            return Ok(target);
        };
        if op == AssignOp::Plain && matches!(target.kind, E::Array(_) | E::Object(_)) {
            self.check_pattern(&target, false)?;
            self.cover = was;
        } else {
            self.cover = was.or(self.cover);
            self.check_target(&target)?;
        }
        self.advance()?;
        let value = self.assign()?;
        Ok(Expr { line: target.line, kind: E::Assign(op, Box::new(target), Box::new(value)) })
    }

    fn check_target(&self, e: &Expr) -> R<()> {
        match &e.kind {
            E::Ident(n) if (n == "eval" || n == "arguments") && self.ctx.strict => {
                self.err(format!("cannot assign to '{n}' here"))
            }
            E::Ident(_) | E::Member(..) | E::Index(..) | E::Private(..) | E::Super(_) => Ok(()),
            _ => self.err("invalid assignment target"),
        }
    }

    fn conditional(&mut self) -> R<Expr> {
        let test = self.binary(0)?;
        if !self.eat("?")? {
            return Ok(test);
        }
        let no_in = std::mem::replace(&mut self.no_in, false);
        let then = self.assign()?;
        self.no_in = no_in;
        self.expect(":")?;
        let other = self.assign()?;
        Ok(Expr { line: test.line, kind: E::Cond(Box::new(test), Box::new(then), Box::new(other)) })
    }

    /// Precedence climbing over the [`BINARY`] and [`LOGIC`] tables.
    fn binary(&mut self, min: u8) -> R<Expr> {
        // `-2 ** 2` is an error, but `(-2) ** 2` is fine.
        let bare_unary = match &self.tok {
            Tok::Punct(p) => ["-", "+", "!", "~"].contains(p),
            Tok::Name(n, false) => ["typeof", "void", "delete"].contains(&n.as_str()),
            _ => false,
        };
        let mut left = if let Tok::Private(n) = &self.tok {
            let (n, line) = (n.clone(), self.line);
            self.advance()?;
            if self.no_in || !self.eat("in")? {
                return self.err("expected 'in' after a private name");
            }
            let obj = Box::new(self.binary(8)?);
            Expr { line, kind: E::HasPrivate(n, obj) }
        } else {
            self.unary()?
        };
        let mut bare = None;
        loop {
            let name = match &self.tok {
                Tok::Punct(p) => *p,
                Tok::Name(n, false) if n == "instanceof" => "instanceof",
                Tok::Name(n, false) if n == "in" && !self.no_in => "in",
                _ => break,
            };
            if let Some(&(_, op, prec)) = BINARY.iter().find(|(s, ..)| *s == name) {
                if prec <= min && !(op == Bin::Exp && prec == min) {
                    break;
                }
                if op == Bin::Exp && bare_unary && matches!(left.kind, E::Unary(..)) {
                    return self.err("put parentheses around a unary operator before '**'");
                }
                self.advance()?;
                // `**` groups to the right, so its right side may hold another `**`.
                let right = self.binary(if op == Bin::Exp { prec - 1 } else { prec })?;
                bare = None;
                left =
                    Expr { line: left.line, kind: E::Binary(op, Box::new(left), Box::new(right)) };
            } else if let Some(&(_, op, prec)) = LOGIC.iter().find(|(s, ..)| *s == name) {
                if prec <= min {
                    break;
                }
                let at = (self.line, self.col);
                self.advance()?;
                let right = self.binary(prec)?;
                let nullish = |l: &Logic| *l == Logic::Nullish;
                if [bare, self.bare_logic].iter().flatten().any(|l| nullish(l) != nullish(&op)) {
                    let message = "put parentheses around '&&' or '||' when mixing it with '??'";
                    return Err(SyntaxError { message: message.into(), line: at.0, col: at.1 });
                }
                bare = Some(op);
                left =
                    Expr { line: left.line, kind: E::Logical(op, Box::new(left), Box::new(right)) };
            } else {
                break;
            }
        }
        self.bare_logic = bare;
        Ok(left)
    }

    fn unary(&mut self) -> R<Expr> {
        self.nest(Self::unary_inner)
    }

    fn unary_inner(&mut self) -> R<Expr> {
        let line = self.line;
        let found = match &self.tok {
            Tok::Punct(p) => UNARY.iter().find(|(s, _)| s == p),
            Tok::Name(n, false) => UNARY.iter().find(|(s, _)| s == n),
            _ => None,
        };
        if let Some(&(_, op)) = found {
            self.advance()?;
            let arg = self.unary()?;
            return Ok(Expr { line, kind: E::Unary(op, Box::new(arg)) });
        }
        if self.is("delete") {
            self.advance()?;
            let arg = self.unary()?;
            return Ok(Expr { line, kind: E::Delete(Box::new(arg)) });
        }
        if self.is("await") && self.ctx.is_async {
            self.advance()?;
            let arg = self.unary()?;
            self.waits += 1;
            return Ok(Expr { line, kind: E::Await(Box::new(arg)) });
        }
        if self.is("++") || self.is("--") {
            let inc = self.is("++");
            self.advance()?;
            let target = self.unary()?;
            self.check_target(&target)?;
            return Ok(Expr {
                line,
                kind: E::Update { inc, prefix: true, target: Box::new(target) },
            });
        }
        let e = self.postfix()?;
        if (self.is("++") || self.is("--")) && !self.nl {
            let inc = self.is("++");
            self.check_target(&e)?;
            self.advance()?;
            return Ok(Expr { line, kind: E::Update { inc, prefix: false, target: Box::new(e) } });
        }
        Ok(e)
    }

    fn arguments(&mut self) -> R<Vec<Expr>> {
        self.expect("(")?;
        let no_in = std::mem::replace(&mut self.no_in, false);
        let mut args = Vec::new();
        self.calls += 1;
        while !self.eat(")")? {
            let waits = self.waits;
            let arg = self.element()?;
            args.push(match self.calls.is_multiple_of(CALLS_IN_ONE) && waits == self.waits {
                true => apart(arg),
                false => arg,
            });
            if !self.is(")") {
                self.expect(",")?;
            }
        }
        self.calls -= 1;
        self.no_in = no_in;
        Ok(args)
    }

    /// One value of a call or an array, or `...` and what to take them from.
    fn element(&mut self) -> R<Expr> {
        let line = self.line;
        if self.eat("...")? {
            let from = Box::new(self.assign()?);
            return Ok(Expr { line, kind: E::Spread(from) });
        }
        self.assign()
    }

    fn postfix(&mut self) -> R<Expr> {
        let (line, is_async) = (self.line, self.is("async"));
        let mut e = if self.is("new") {
            self.advance()?;
            if self.eat(".")? {
                self.expect("target")?;
                self.ctx.new_target = true;
                Expr { line, kind: E::Ident("%new".into()) }
            } else {
                let callee = self.member_only()?;
                let args = if self.is("(") { self.arguments()? } else { Vec::new() };
                Expr { line, kind: E::New(Box::new(callee), args) }
            }
        } else {
            self.primary()?
        };
        let mut chain = false;
        loop {
            let line = self.line;
            if self.is("(") {
                let async_call = is_async && matches!(&e.kind, E::Ident(n) if n == "async");
                let args = self.arguments()?;
                if async_call && self.is("=>") && !self.nl {
                    return self.arrow(args, true, line);
                }
                e = Expr { line: e.line.max(line), kind: E::Call(Box::new(e), args) };
            } else if self.eat("?.")? {
                chain = true;
                e = Expr { line, kind: E::Link(Box::new(e)) };
                if !self.is("(") && !self.is("[") {
                    e = self.dot(e)?;
                }
            } else if chain && matches!(self.tok, Tok::Template { .. }) {
                return self.err("a template cannot follow '?.'");
            } else if !self.member_step(&mut e)? {
                return Ok(if chain { Expr { line, kind: E::Chain(Box::new(e)) } } else { e });
            }
        }
    }

    /// The name after a `.`
    fn dot(&mut self, base: Expr) -> R<Expr> {
        let line = base.line;
        let kind = match self.advance()? {
            Tok::Name(n, _) => E::Member(Box::new(base), n),
            Tok::Private(n) if !self.private.is_empty() => E::Private(Box::new(base), n),
            _ => return self.err("expected a property name after '.'"),
        };
        Ok(Expr { line, kind })
    }

    /// The callee of `new`: a primary expression with `.x` and `[x]` but no calls.
    fn member_only(&mut self) -> R<Expr> {
        let mut e = if self.is("new") { self.postfix()? } else { self.primary()? };
        while self.member_step(&mut e)? {}
        Ok(e)
    }

    /// Reads one `.name`, `[key]` or tagged template after `e`.
    fn member_step(&mut self, e: &mut Expr) -> R<bool> {
        let line = e.line;
        let base = std::mem::replace(e, Expr { line, kind: E::Null });
        *e = if self.eat(".")? {
            self.dot(base)?
        } else if self.eat("[")? {
            let no_in = std::mem::replace(&mut self.no_in, false);
            let key = self.expression()?;
            self.no_in = no_in;
            self.expect("]")?;
            Expr { line, kind: E::Index(Box::new(base), Box::new(key)) }
        } else if let Tok::Template { .. } = &self.tok {
            let Tok::Template { cooked, raw, tail } = self.advance()? else { unreachable!() };
            let (pieces, exprs) = self.template((cooked, raw), tail)?;
            Expr { line, kind: E::Tagged(Box::new(base), pieces, exprs) }
        } else {
            *e = base;
            return Ok(false);
        };
        Ok(true)
    }

    fn primary(&mut self) -> R<Expr> {
        // Errors about the token being read point at its start.
        let (line, col) = (self.line, self.col);
        let fail = |msg: String| Err(SyntaxError { message: msg, line, col });
        // The lexer stands just after the `/`: it goes on from there.
        if let Tok::Punct(p @ ("/" | "/=")) = self.tok {
            let Tok::Regex(body, flags) = self.lx.regex(&p[1..])? else { unreachable!() };
            self.advance()?;
            crate::regex::met(&body, &flags);
            return Ok(Expr { line, kind: E::Regex(body, flags) });
        }
        let kind = match self.advance()? {
            Tok::Num(n) => E::Num(n),
            Tok::Big(n) => E::Big(n),
            Tok::Str(s) => E::Str(s),
            Tok::Template { cooked, raw, tail } => {
                let (pieces, exprs) = self.template((cooked, raw), tail)?;
                let pieces: Option<Vec<_>> = pieces.into_iter().map(|p| p.0).collect();
                match pieces {
                    Some(pieces) => E::Template(pieces, exprs),
                    None => return fail("a bad escape in a template".into()),
                }
            }
            Tok::Punct("(") => return self.parens(line),
            Tok::Punct("[") => {
                let no_in = std::mem::replace(&mut self.no_in, false);
                let mut items = Vec::new();
                while !self.eat("]")? {
                    if self.is(",") {
                        self.advance()?;
                        items.push(None);
                        continue;
                    }
                    items.push(Some(self.element()?));
                    if !self.is("]") {
                        self.expect(",")?;
                    }
                }
                self.no_in = no_in;
                E::Array(items)
            }
            Tok::Punct("{") => self.object()?,
            Tok::Name(n, escaped) => match n.as_str() {
                _ if escaped && RESERVED.contains(&n.as_str()) => {
                    return fail("keywords cannot use escapes".into());
                }
                "true" => E::Bool(true),
                "false" => E::Bool(false),
                "null" => E::Null,
                "this" if self.ctx.derived => E::Ident("%this".into()),
                "this" => E::This,
                "function" => E::Func(self.function(false, false, line)?),
                "async" if self.is("function") && !self.nl => {
                    self.advance()?;
                    E::Func(self.function(false, true, line)?)
                }
                "class" => E::Class(Box::new(self.class(false, line)?)),
                "super" => {
                    if self.is("(") {
                        self.ctx.new_target = true;
                        E::SuperCall(self.arguments()?)
                    } else if self.eat(".")? {
                        match self.advance()? {
                            Tok::Name(n, _) => {
                                E::Super(Box::new(Key::Name(n.encode_utf16().collect())))
                            }
                            _ => return self.err("expected a property name after 'super.'"),
                        }
                    } else {
                        self.expect("[")?;
                        let key = self.expression()?;
                        self.expect("]")?;
                        E::Super(Box::new(Key::Computed(key)))
                    }
                }
                "import" => {
                    if self.eat(".")? {
                        self.expect("meta")?;
                        E::Ident("%meta".into())
                    } else {
                        let mut args = self.arguments()?;
                        if args.is_empty() {
                            return fail("import() needs an address".into());
                        }
                        E::Import(Box::new(args.swap_remove(0)))
                    }
                }
                "arguments" => {
                    self.ctx.args = true;
                    match self.is("=>") {
                        true => return fail("'arguments' cannot be a parameter here".into()),
                        false => E::Ident(n),
                    }
                }
                _ if RESERVED.contains(&n.as_str()) => {
                    return fail(format!("unexpected '{n}'"));
                }
                _ => {
                    if self.is("=>") {
                        let one = vec![Expr { line, kind: E::Ident(n) }];
                        return self.arrow(one, false, line);
                    }
                    E::Ident(n)
                }
            },
            Tok::Eof => return fail("unexpected end of the script".into()),
            t => {
                self.tok = t;
                return fail(format!("unexpected {}", self.describe()));
            }
        };
        Ok(Expr { line, kind })
    }

    /// After `(`: a parenthesized expression, or an arrow function's parameters.
    fn parens(&mut self, line: u32) -> R<Expr> {
        let no_in = std::mem::replace(&mut self.no_in, false);
        let mut list = Vec::new();
        // Only parameters may be empty, end in a comma or have a `...`.
        let mut params = false;
        loop {
            if self.is(")") {
                params = true;
                break;
            }
            params |= self.is("...");
            list.push(self.element()?);
            if !self.eat(",")? {
                break;
            }
        }
        self.no_in = no_in;
        self.expect(")")?;
        if self.is("=>") && !self.nl {
            return self.arrow(list, false, line);
        }
        if params {
            return self.err("expected '=>' after parameters");
        }
        Ok(match list.len() {
            1 => {
                let e = list.pop().expect("one");
                // `(a, b)` is no pattern, and `(a?.b).c` no longer one chain.
                match e.kind {
                    E::Array(_) | E::Object(_) => Expr { line, kind: E::Seq(vec![e]) },
                    _ => e,
                }
            }
            _ => Expr { line, kind: E::Seq(list) },
        })
    }

    /// Reads the rest of a template literal after its first piece.
    #[allow(clippy::type_complexity)]
    fn template(
        &mut self,
        first: (Option<Vec<u16>>, Vec<u16>),
        mut tail: bool,
    ) -> R<(Vec<(Option<Vec<u16>>, Vec<u16>)>, Vec<Expr>)> {
        let mut strs = vec![first];
        let mut exprs = Vec::new();
        let no_in = std::mem::replace(&mut self.no_in, false);
        while !tail {
            exprs.push(self.expression()?);
            if !self.is("}") {
                return self.err("expected '}' in template");
            }
            // The lexer already stands just after the `}`.
            match self.lx.template()? {
                Tok::Template { cooked, raw, tail: t } => {
                    strs.push((cooked, raw));
                    tail = t;
                }
                _ => unreachable!("template() returns template pieces"),
            }
            self.advance()?;
        }
        self.no_in = no_in;
        Ok((strs, exprs))
    }

    fn object(&mut self) -> R<E> {
        let no_in = std::mem::replace(&mut self.no_in, false);
        let mut props = Vec::new();
        while !self.eat("}")? {
            props.push(self.prop()?);
            if !self.is("}") {
                self.expect(",")?;
            }
        }
        self.no_in = no_in;
        Ok(E::Object(props))
    }

    fn prop(&mut self) -> R<Prop> {
        let line = self.line;
        if self.eat("...")? {
            return Ok(Prop::Spread(self.assign()?));
        }
        let outer = std::mem::replace(&mut self.ctx.derived, false);
        let r = self.prop_inner(outer, line);
        self.ctx.derived = outer;
        r
    }

    fn prop_inner(&mut self, derived: bool, line: u32) -> R<Prop> {
        let star = self.eat("*")?;
        let word = match &self.tok {
            Tok::Name(n, false) if !star => n.clone(),
            _ => String::new(),
        };
        let escaped = matches!(&self.tok, Tok::Name(_, true));
        let key = self.key()?;
        if let Key::Private(_) = key {
            return self.err("private names belong to classes");
        }
        let plain = [":", "(", ",", "}", "="].iter().any(|t| self.is(t));
        if !plain && matches!(word.as_str(), "get" | "set") {
            let key = self.key()?;
            let f = self.method("", FnKind::Plain, line)?;
            return Ok(match word.as_str() {
                "get" => Prop::Getter(key, f),
                _ => Prop::Setter(key, f),
            });
        }
        if !plain && word == "async" && !self.nl {
            let star = self.eat("*")?;
            let key = self.key()?;
            let f = self.method("", fn_kind(true, star), line)?;
            return Ok(Prop::Value(key, f));
        }
        if self.is("(") {
            // A method: `{ f() { ... } }`.
            let f = self.method("", fn_kind(false, star), line)?;
            return Ok(Prop::Value(key, f));
        }
        // Values are outside the object: a `this` in them is the one around.
        self.ctx.derived = derived;
        if star {
            return self.err("expected a method");
        }
        if self.eat(":")? {
            return Ok(Prop::Value(key, self.assign()?));
        }
        // Shorthand: `{ a }` means `{ a: a }`.
        let Key::Name(units) = &key else { return self.err("expected ':'") };
        let name = String::from_utf16_lossy(units);
        if (word.is_empty() && !escaped) || RESERVED.contains(&name.as_str()) {
            return self.err(format!("unexpected '{name}'"));
        }
        if name == "arguments" {
            self.ctx.args = true;
        }
        let value = Expr { line, kind: E::Ident(name) };
        if self.is("=") {
            let here = (self.line, self.col);
            let value = self.with_default(value)?;
            self.cover = self.cover.or(Some(here));
            return Ok(Prop::Value(key, value));
        }
        Ok(Prop::Value(key, value))
    }
}

fn fn_kind(is_async: bool, star: bool) -> FnKind {
    match (star, is_async) {
        (false, false) => FnKind::Plain,
        (true, false) => FnKind::Generator,
        (false, true) => FnKind::Async,
        (true, true) => FnKind::AsyncGenerator,
    }
}

/// Every name a pattern sets.
pub(crate) fn pattern_names(e: &Expr, out: &mut Vec<String>) {
    match &e.kind {
        E::Ident(n) => out.push(n.clone()),
        E::Array(items) => items.iter().flatten().for_each(|x| pattern_names(x, out)),
        E::Object(props) => props.iter().for_each(|p| match p {
            Prop::Value(_, v) | Prop::Spread(v) => pattern_names(v, out),
            _ => {}
        }),
        E::Spread(t) | E::Assign(_, t, _) => pattern_names(t, out),
        _ => {}
    }
}
