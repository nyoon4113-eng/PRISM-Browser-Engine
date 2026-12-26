// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The lexer, the parser and the compiler's errors.

mod common;

use prism_js::lexer::{Lexer, Tok};
use prism_js::parser::parse;

fn tokens(src: &str) -> Vec<Tok> {
    let chars: Vec<char> = src.chars().collect();
    let mut lx = Lexer::new(&chars);
    let mut out = Vec::new();
    loop {
        match lx.token().expect("valid tokens") {
            Tok::Eof => return out,
            t => out.push(t),
        }
    }
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

#[test]
fn lexer_reads_each_kind_of_token() {
    use Tok::*;
    let name = |s: &str| Name(s.into(), false);
    assert_eq!(
        tokens("let x1 = 0x1F + .5e1 >>>= 'a\\n' // comment\n /* block */ $_"),
        vec![
            name("let"),
            name("x1"),
            Punct("="),
            Num(31.0),
            Punct("+"),
            Num(5.0),
            Punct(">>>="),
            Str(utf16("a\n")),
            name("$_"),
        ]
    );
    assert_eq!(tokens("1_000 0b11 0o17 1e-2"), vec![Num(1000.0), Num(3.0), Num(15.0), Num(0.01)]);
    assert_eq!(tokens("\"\\u{1F600}\\x41\""), vec![Str(utf16("\u{1F600}A"))]);
    assert_eq!(tokens("\\u0061b"), vec![Name("ab".into(), true)]);
}

#[test]
fn template_literals_split_into_pieces() {
    let stmts = parse("`a${1}b${2}c`").expect("parses");
    assert_eq!(stmts.len(), 1);
    assert_eq!(common::eval("`a${1}b${2 + 3}c${'d'}`"), "a1b5cd");
    assert_eq!(common::eval("`x\\`y${`in${1}ner`}`"), "x`yin1ner");
}

#[test]
fn syntax_errors_give_line_and_column() {
    let cases = [
        ("let 1 = 2;", 1, 5),
        ("-2 ** 2", 1, 4),
        ("var a;\n  a +;", 2, 6),
        ("if (x {", 1, 7),
        ("x = \"open", 1, 5),
        ("let a = 1;\nlet a = 2;", 2, 1),
        ("function f(p) { let p; }", 1, 1),
        ("1 = 2", 1, 3),
        ("x => { return }\n  @", 2, 3),
        ("`a${1`", 1, 6),
        ("break;", 1, 1),
        ("class A { constructor() {} ", 1, 28),
        ("x = /re", 1, 5),
        ("x = { a = 1 }", 1, 9),
        ("async () => { let { ...a, b } = c }", 1, 1),
        ("'use strict'; with (a) {}", 1, 15),
        ("a && b ?? c", 1, 8),
        ("a ?? b || c", 1, 3),
        ("x = 0_1", 1, 6),
        ("x = 1__0", 1, 6),
        ("x = 10._1", 1, 8),
        ("switch (0) { case 1: function f() {} default: let f }", 1, 1),
    ];
    for (src, line, col) in cases {
        let e = parse(src).err().or_else(|| {
            let (mut vm, _) = common::engine(Default::default());
            match vm.run(src) {
                Err(prism_js::JsError::Syntax(e)) => Some(e),
                _ => None,
            }
        });
        let e = e.unwrap_or_else(|| panic!("{src:?} should not parse"));
        assert_eq!((e.line, e.col), (line, col), "{src:?}: {}", e.message);
    }
}

#[test]
fn automatic_semicolons() {
    assert_eq!(common::run("let a = 1\nlet b = 2\nconsole.log(a + b)"), "3\n");
    assert_eq!(common::run("function f() { return\n 1 }\nconsole.log(f())"), "undefined\n");
    assert_eq!(common::run("let i = 0\ni\n++i\nconsole.log(i)"), "1\n");
}

#[test]
fn operator_precedence() {
    let cases = [
        ("1 + 2 * 3", "7"),
        ("2 ** 3 ** 2", "512"),
        ("(-2) ** 2", "4"),
        ("1 < 2 == true", "true"),
        ("1 || 0 && 0", "1"),
        ("null ?? 2 + 3", "5"),
        ("(0 && 1) ?? 2", "0"),
        ("null ?? (0 || 3)", "3"),
        ("1_000.5_5 + 0x1_F", "1031.55"),
        ("!1 + 1", "1"),
        ("typeof 1 + 2", "number2"),
        ("1 ? 2 : 3 ? 4 : 5", "2"),
        ("6 / 3 / 2", "1"),
        ("1 - -1", "2"),
        ("1 << 2 + 1", "8"),
    ];
    for (src, want) in cases {
        assert_eq!(common::eval(src), want, "{src}");
    }
}
