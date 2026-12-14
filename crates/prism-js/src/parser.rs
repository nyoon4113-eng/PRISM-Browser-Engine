// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The parser: a hand-written recursive-descent parser that builds the
//! syntax tree in [`crate::ast`].
//!
//! Binary operators use one precedence table instead of one function per
//! level. Features outside PRISM's current subset (classes, regular
//! expressions and so on) fail with a "not supported yet" error.

use crate::ast::*;
use crate::lexer::{Lexer, SyntaxError, Tok};
use std::rc::Rc;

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
const LOGIC: &[(&str, Logic, u8)] = &[
    ("??", Logic::Nullish, 1),
    ("||", Logic::Or, 2),
    ("&&", Logic::And, 3),
];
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
/// Keywords that start a feature PRISM does not support yet.
const NOT_YET: &[&str] = &[
    "class", "delete", "with", "debugger", "import", "export", "super",
];

/// Parses a whole script.
pub fn parse(source: &str) -> Result<Vec<Stmt>, SyntaxError> {
    let chars: Vec<char> = source.chars().collect();
    let mut p = Parser {
        lx: Lexer::new(&chars),
        tok: Tok::Eof,
        line: 1,
        col: 1,
        nl: false,
        in_function: false,
        no_in: false,
        depth: 0,
    };
    p.advance()?;
    let mut body = Vec::new();
    while p.tok != Tok::Eof {
        body.push(p.statement()?);
    }
    Ok(body)
}

struct Parser<'a> {
    lx: Lexer<'a>,
    tok: Tok,
    line: u32,
    col: u32,
    nl: bool,
    in_function: bool,
    /// True while parsing a `for` loop's first part, where `in` is not
    /// an operator.
    no_in: bool,
    /// How deeply statements and expressions are nested right now.
    depth: u32,
}

/// The deepest nesting the parser accepts. Deeper code would use up the
/// Rust stack in the parser and the compiler.
const MAX_NESTING: u32 = 150;

type R<T> = Result<T, SyntaxError>;

impl Parser<'_> {
    fn advance(&mut self) -> R<Tok> {
        let next = self.lx.token()?;
        self.line = self.lx.tok_line;
        self.col = self.lx.tok_col;
        self.nl = self.lx.newline_before;
        Ok(std::mem::replace(&mut self.tok, next))
    }

    fn err<T>(&self, msg: impl Into<String>) -> R<T> {
        Err(SyntaxError {
            message: msg.into(),
            line: self.line,
            col: self.col,
        })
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
            Tok::Punct("[") | Tok::Punct("{") => self.err("destructuring is not supported yet"),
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
            "let"
                if matches!(
                    self.peek(),
                    Tok::Name(..) | Tok::Punct("[") | Tok::Punct("{")
                ) =>
            {
                self.declaration()
            }
            "function" => {
                self.advance()?;
                if self.is("*") {
                    return self.err("generators are not supported yet");
                }
                Ok(S::Func(self.function(true, self.line)?))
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
                if !self.in_function {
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
                Ok(if word == "break" {
                    S::Break(label)
                } else {
                    S::Continue(label)
                })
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
            w if NOT_YET.contains(&w) => self.err(format!("'{w}' is not supported yet")),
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
            let name = self.binding_name()?;
            let init = if self.eat("=")? {
                Some(self.assign()?)
            } else {
                None
            };
            if init.is_none() && kind == DeclKind::Const && !self.no_in {
                return self.err("missing value in const declaration");
            }
            list.push((name, init));
            if !self.eat(",")? {
                break;
            }
        }
        if !self.no_in {
            self.semicolon()?;
        }
        Ok(S::Decl(kind, list))
    }

    fn paren_expr(&mut self) -> R<Expr> {
        self.expect("(")?;
        let e = self.expression()?;
        self.expect(")")?;
        Ok(e)
    }

    fn for_loop(&mut self) -> R<S> {
        self.advance()?;
        if self.is("await") {
            return self.err("for await is not supported yet");
        }
        self.expect("(")?;
        self.no_in = true;
        let init = if self.is(";") {
            None
        } else if self.is("var")
            || self.is("const")
            || (self.is("let") && matches!(self.peek(), Tok::Name(..)))
        {
            let line = self.line;
            Some(Box::new(Stmt {
                line,
                kind: self.declaration()?,
            }))
        } else {
            let line = self.line;
            Some(Box::new(Stmt {
                line,
                kind: S::Expr(self.expression()?),
            }))
        };
        self.no_in = false;
        if self.is("in") || self.is("of") {
            return self.err("for-in and for-of loops are not supported yet");
        }
        if let Some(Stmt {
            kind: S::Decl(DeclKind::Const, list),
            ..
        }) = init.as_deref()
            && list.iter().any(|(_, v)| v.is_none())
        {
            return self.err("missing value in const declaration");
        }
        self.expect(";")?;
        let test = if self.is(";") {
            None
        } else {
            Some(self.expression()?)
        };
        self.expect(";")?;
        let update = if self.is(")") {
            None
        } else {
            Some(self.expression()?)
        };
        self.expect(")")?;
        Ok(S::For {
            init,
            test,
            update,
            body: Box::new(self.sub_statement(false)?),
        })
    }

    fn try_statement(&mut self) -> R<S> {
        self.advance()?;
        let block = self.block()?;
        let (mut param, mut catch, mut finally) = (None, None, None);
        if self.eat("catch")? {
            if self.eat("(")? {
                param = Some(self.binding_name()?);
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
        Ok(S::Try {
            block,
            param,
            catch,
            finally,
        })
    }

    fn switch(&mut self) -> R<S> {
        self.advance()?;
        let value = self.paren_expr()?;
        self.expect("{")?;
        let mut cases = Vec::new();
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
            let mut body = Vec::new();
            while !self.is("case") && !self.is("default") && !self.is("}") {
                if self.tok == Tok::Eof {
                    return self.err("missing '}'");
                }
                body.push(self.statement()?);
            }
            cases.push((test, body));
        }
        Ok(S::Switch(value, cases))
    }

    /// Parses a function after the `function` keyword (or a method name).
    fn function(&mut self, needs_name: bool, line: u32) -> R<Rc<Function>> {
        let name = if matches!(self.tok, Tok::Name(..)) && !self.is("(") {
            Some(self.binding_name()?)
        } else if needs_name {
            return self.err("a function statement needs a name");
        } else {
            None
        };
        self.expect("(")?;
        let mut params = Vec::new();
        while !self.eat(")")? {
            if self.is("...") {
                return self.err("rest parameters are not supported yet");
            }
            params.push(self.binding_name()?);
            if self.is("=") {
                return self.err("default parameters are not supported yet");
            }
            if !self.is(")") {
                self.expect(",")?;
            }
        }
        let body = self.function_body()?;
        Ok(Rc::new(Function {
            name,
            params,
            body,
            arrow: false,
            line,
        }))
    }

    fn function_body(&mut self) -> R<Vec<Stmt>> {
        let (outer_fn, outer_in) = (
            std::mem::replace(&mut self.in_function, true),
            std::mem::replace(&mut self.no_in, false),
        );
        let body = self.block();
        self.in_function = outer_fn;
        self.no_in = outer_in;
        body
    }

    /// Parses an arrow function's body after `=>`.
    fn arrow(&mut self, params: Vec<String>, line: u32) -> R<Expr> {
        if self.nl {
            return self.err("line break before '=>'");
        }
        self.expect("=>")?;
        let body = if self.is("{") {
            self.function_body()?
        } else {
            let e = self.assign()?;
            vec![Stmt {
                line: e.line,
                kind: S::Return(Some(e)),
            }]
        };
        Ok(Expr {
            line,
            kind: E::Func(Rc::new(Function {
                name: None,
                params,
                body,
                arrow: true,
                line,
            })),
        })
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
        Ok(Expr {
            line,
            kind: E::Seq(list),
        })
    }

    fn assign(&mut self) -> R<Expr> {
        self.nest(Self::assign_inner)
    }

    fn assign_inner(&mut self) -> R<Expr> {
        let target = self.conditional()?;
        let op = match &self.tok {
            Tok::Punct(p) => ASSIGN.iter().find(|(s, _)| s == p).map(|&(_, op)| op),
            _ => None,
        };
        let Some(op) = op else { return Ok(target) };
        if !matches!(target.kind, E::Ident(_) | E::Member(..) | E::Index(..)) {
            return if matches!(target.kind, E::Array(_) | E::Object(_)) {
                self.err("destructuring is not supported yet")
            } else {
                self.err("invalid assignment target")
            };
        }
        self.check_target(&target)?;
        self.advance()?;
        let value = self.assign()?;
        Ok(Expr {
            line: target.line,
            kind: E::Assign(op, Box::new(target), Box::new(value)),
        })
    }

    fn check_target(&self, e: &Expr) -> R<()> {
        match &e.kind {
            E::Ident(n) if n == "eval" || n == "arguments" => {
                self.err(format!("cannot assign to '{n}' here"))
            }
            E::Ident(_) | E::Member(..) | E::Index(..) => Ok(()),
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
        Ok(Expr {
            line: test.line,
            kind: E::Cond(Box::new(test), Box::new(then), Box::new(other)),
        })
    }

    /// Precedence climbing over the [`BINARY`] and [`LOGIC`] tables.
    fn binary(&mut self, min: u8) -> R<Expr> {
        // `-2 ** 2` is an error, but `(-2) ** 2` is fine.
        let bare_unary = match &self.tok {
            Tok::Punct(p) => ["-", "+", "!", "~"].contains(p),
            Tok::Name(n, false) => ["typeof", "void", "delete"].contains(&n.as_str()),
            _ => false,
        };
        let mut left = self.unary()?;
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
                left = Expr {
                    line: left.line,
                    kind: E::Binary(op, Box::new(left), Box::new(right)),
                };
            } else if let Some(&(_, op, prec)) = LOGIC.iter().find(|(s, ..)| *s == name) {
                if prec <= min {
                    break;
                }
                self.advance()?;
                let right = self.binary(prec)?;
                left = Expr {
                    line: left.line,
                    kind: E::Logical(op, Box::new(left), Box::new(right)),
                };
            } else {
                break;
            }
        }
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
            return Ok(Expr {
                line,
                kind: E::Unary(op, Box::new(arg)),
            });
        }
        if self.is("delete") {
            return self.err("'delete' is not supported yet");
        }
        if self.is("++") || self.is("--") {
            let inc = self.is("++");
            self.advance()?;
            let target = self.unary()?;
            self.check_target(&target)?;
            return Ok(Expr {
                line,
                kind: E::Update {
                    inc,
                    prefix: true,
                    target: Box::new(target),
                },
            });
        }
        let e = self.postfix()?;
        if (self.is("++") || self.is("--")) && !self.nl {
            let inc = self.is("++");
            self.check_target(&e)?;
            self.advance()?;
            return Ok(Expr {
                line,
                kind: E::Update {
                    inc,
                    prefix: false,
                    target: Box::new(e),
                },
            });
        }
        Ok(e)
    }

    fn arguments(&mut self) -> R<Vec<Expr>> {
        self.expect("(")?;
        let no_in = std::mem::replace(&mut self.no_in, false);
        let mut args = Vec::new();
        while !self.eat(")")? {
            if self.is("...") {
                return self.err("spread arguments are not supported yet");
            }
            args.push(self.assign()?);
            if !self.is(")") {
                self.expect(",")?;
            }
        }
        self.no_in = no_in;
        Ok(args)
    }

    fn postfix(&mut self) -> R<Expr> {
        let mut e = if self.is("new") {
            let line = self.line;
            self.advance()?;
            if self.is(".") {
                return self.err("new.target is not supported yet");
            }
            let callee = self.member_only()?;
            let args = if self.is("(") {
                self.arguments()?
            } else {
                Vec::new()
            };
            Expr {
                line,
                kind: E::New(Box::new(callee), args),
            }
        } else {
            self.primary()?
        };
        loop {
            let line = self.line;
            if self.is("(") {
                let args = self.arguments()?;
                e = Expr {
                    line: e.line.max(line),
                    kind: E::Call(Box::new(e), args),
                };
            } else if !self.member_step(&mut e)? {
                return Ok(e);
            }
        }
    }

    /// The callee of `new`: a primary expression with `.x` and `[x]` but no calls.
    fn member_only(&mut self) -> R<Expr> {
        let mut e = if self.is("new") {
            self.postfix()?
        } else {
            self.primary()?
        };
        while self.member_step(&mut e)? {}
        Ok(e)
    }

    /// Reads one `.name`, `[key]` or tagged template after `e`.
    fn member_step(&mut self, e: &mut Expr) -> R<bool> {
        let line = e.line;
        let base = std::mem::replace(
            e,
            Expr {
                line,
                kind: E::Null,
            },
        );
        *e = if self.eat(".")? {
            match self.advance()? {
                Tok::Name(n, _) => Expr {
                    line,
                    kind: E::Member(Box::new(base), n),
                },
                Tok::Punct("#") => return self.err("private names are not supported yet"),
                _ => return self.err("expected a property name after '.'"),
            }
        } else if self.eat("[")? {
            let no_in = std::mem::replace(&mut self.no_in, false);
            let key = self.expression()?;
            self.no_in = no_in;
            self.expect("]")?;
            Expr {
                line,
                kind: E::Index(Box::new(base), Box::new(key)),
            }
        } else if self.is("?.") {
            return self.err("optional chaining is not supported yet");
        } else if matches!(self.tok, Tok::Template { .. }) {
            return self.err("tagged templates are not supported yet");
        } else {
            *e = base;
            return Ok(false);
        };
        Ok(true)
    }

    fn primary(&mut self) -> R<Expr> {
        // Errors about the token being read point at its start.
        let (line, col) = (self.line, self.col);
        let fail = |msg: String| {
            Err(SyntaxError {
                message: msg,
                line,
                col,
            })
        };
        let kind = match self.advance()? {
            Tok::Num(n) => E::Num(n),
            Tok::Str(s) => E::Str(s),
            Tok::Template { cooked, tail } => self.template(cooked, tail)?,
            Tok::Punct("(") => return self.parens(line),
            Tok::Punct("[") => {
                let mut items = Vec::new();
                while !self.eat("]")? {
                    if self.is(",") {
                        self.advance()?;
                        items.push(None);
                        continue;
                    }
                    if self.is("...") {
                        return self.err("spread is not supported yet");
                    }
                    items.push(Some(self.assign()?));
                    if !self.is("]") {
                        self.expect(",")?;
                    }
                }
                E::Array(items)
            }
            Tok::Punct("{") => self.object()?,
            Tok::Punct("/") | Tok::Punct("/=") => {
                return fail("regular expressions are not supported yet".into());
            }
            Tok::Name(n, escaped) => match n.as_str() {
                _ if escaped && RESERVED.contains(&n.as_str()) => {
                    return fail("keywords cannot use escapes".into());
                }
                "true" => E::Bool(true),
                "false" => E::Bool(false),
                "null" => E::Null,
                "this" => E::This,
                "function" => {
                    if self.is("*") {
                        return self.err("generators are not supported yet");
                    }
                    E::Func(self.function(false, line)?)
                }
                "class" | "super" | "import" => {
                    return fail(format!("'{n}' is not supported yet"));
                }
                _ if RESERVED.contains(&n.as_str()) => {
                    return fail(format!("unexpected '{n}'"));
                }
                _ => {
                    if self.is("=>") {
                        return self.arrow(vec![n], line);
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
        if self.eat(")")? {
            return self.arrow(Vec::new(), line);
        }
        let no_in = std::mem::replace(&mut self.no_in, false);
        let e = self.expression()?;
        self.no_in = no_in;
        self.expect(")")?;
        if !self.is("=>") {
            return Ok(e);
        }
        let list = match e.kind {
            E::Seq(list) => list,
            other => vec![Expr { line, kind: other }],
        };
        let mut params = Vec::new();
        for p in list {
            match p.kind {
                E::Ident(n) if n != "eval" && n != "arguments" => params.push(n),
                _ => return self.err("arrow function parameters must be plain names"),
            }
        }
        self.arrow(params, line)
    }

    /// Reads the rest of a template literal after its first piece.
    fn template(&mut self, first: Vec<u16>, mut tail: bool) -> R<E> {
        let mut strs = vec![first];
        let mut exprs = Vec::new();
        while !tail {
            exprs.push(self.expression()?);
            if !self.is("}") {
                return self.err("expected '}' in template");
            }
            // The lexer already stands just after the `}`.
            match self.lx.template()? {
                Tok::Template { cooked, tail: t } => {
                    strs.push(cooked);
                    tail = t;
                }
                _ => unreachable!("template() returns template pieces"),
            }
            self.advance()?;
        }
        Ok(E::Template(strs, exprs))
    }

    fn object(&mut self) -> R<E> {
        let mut props = Vec::new();
        while !self.eat("}")? {
            let line = self.line;
            if self.is("...") {
                return self.err("object spread is not supported yet");
            }
            let key = match self.advance()? {
                Tok::Name(n, _) => {
                    if (n == "get" || n == "set" || n == "async")
                        && !self.is(":")
                        && !self.is("(")
                        && !self.is(",")
                        && !self.is("}")
                    {
                        return self
                            .err("getters, setters and async methods are not supported yet");
                    }
                    if !self.is(":") && !self.is("(") {
                        // Shorthand: `{ a }` means `{ a: a }`.
                        if RESERVED.contains(&n.as_str()) {
                            return self.err(format!("unexpected '{n}'"));
                        }
                        props.push((
                            Key::Name(n.encode_utf16().collect()),
                            Expr {
                                line,
                                kind: E::Ident(n),
                            },
                        ));
                        if !self.is("}") {
                            self.expect(",")?;
                        }
                        continue;
                    }
                    Key::Name(n.encode_utf16().collect())
                }
                Tok::Str(s) => Key::Name(s),
                Tok::Num(n) => Key::Name(crate::convert::num_to_string(n).encode_utf16().collect()),
                Tok::Punct("[") => {
                    let k = self.assign()?;
                    self.expect("]")?;
                    Key::Computed(k)
                }
                Tok::Punct("*") => return self.err("generator methods are not supported yet"),
                _ => return self.err("expected a property name"),
            };
            let value = if self.is("(") {
                // A method: `{ f() { ... } }`.
                let f = self.function(false, line)?;
                Expr {
                    line,
                    kind: E::Func(f),
                }
            } else {
                self.expect(":")?;
                self.assign()?
            };
            props.push((key, value));
            if !self.is("}") {
                self.expect(",")?;
            }
        }
        Ok(E::Object(props))
    }
}
