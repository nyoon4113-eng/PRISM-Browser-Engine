// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Rainbow typing: each instruction records the right type colors.

mod common;

use prism_js::ops::{Feedback, TABLE};
use prism_js::value::color;
use prism_js::{Engine, Options};

/// Each case: a script with a function `t`, an instruction inside `t`,
/// and the colors it must show after the run (as the disassembler prints
/// them).
const CASES: &[(&str, &str, &str)] = &[
    ("function t(a, b) { return a + b } t(1, 2); t('x', 2.5)", "Add", "int|str, int|num"),
    ("function t(a, b) { return a - b } t(1, null)", "Sub", "int, nullish"),
    ("function t(a, b) { return a * b } t(0.5, true)", "Mul", "num, bool"),
    ("function t(a, b) { return a / b } t([], {})", "Div", "arr, obj"),
    ("function t(a, b) { return a % b } t(t, 1)", "Mod", "fn, int"),
    ("function t(a, b) { return a ** b } t(2, -0)", "Exp", "int, num"),
    ("function t(a, b) { return a & b } t(2 ** 31, 1)", "BitAnd", "num, int"),
    ("function t(a, b) { return a | b } t(NaN, 1)", "BitOr", "num, int"),
    ("function t(a, b) { return a ^ b } t('1', 1)", "BitXor", "str, int"),
    ("function t(a, b) { return a << b } t(1, 2)", "Shl", "int, int"),
    ("function t(a, b) { return a >> b } t(-1, 2)", "Shr", "int, int"),
    ("function t(a, b) { return a >>> b } t(1, undefined)", "UShr", "int, nullish"),
    ("function t(a, b) { return a == b } t(1, '1')", "Eq", "int, str"),
    ("function t(a, b) { return a != b } t(null, 0)", "Ne", "nullish, int"),
    ("function t(a, b) { return a === b } t(true, false)", "StrictEq", "bool, bool"),
    ("function t(a, b) { return a !== b } t({}, [])", "StrictNe", "obj, arr"),
    ("function t(a, b) { return a < b } t(1, 2); t('a', 'b')", "Lt", "int|str, int|str"),
    ("function t(a, b) { return a <= b } t(1.5, 2)", "Le", "num, int"),
    ("function t(a, b) { return a > b } t(1, 2)", "Gt", "int, int"),
    ("function t(a, b) { return a >= b } t(1, 2)", "Ge", "int, int"),
    ("function t(a, b) { if (a < b) return 1 } t(1, 2)", "JmpNotLt", "int, int"),
    ("function t(a, b) { if (!(a < b)) return 1 } t(1, 2)", "JmpLt", "int, int"),
    ("function t(a, b) { if (a <= b) return 1 } t('a', 1)", "JmpNotLe", "str, int"),
    ("function t(a, b) { if (!(a <= b)) return 1 } t('a', 1)", "JmpLe", "str, int"),
    ("function t(a, b) { if (a > b) return 1 } t(0.5, 2)", "JmpNotGt", "num, int"),
    ("function t(a, b) { if (!(a > b)) return 1 } t(0.5, 2)", "JmpGt", "num, int"),
    ("function t(a, b) { if (a >= b) return 1 } t(1, null)", "JmpNotGe", "int, nullish"),
    ("function t(a, b) { if (!(a >= b)) return 1 } t(1, null)", "JmpGe", "int, nullish"),
    ("function t(a) { for (let i = 0; i < a; i++); } t(2)", "IncJmpLt", "int, int"),
    ("function t(a) { return -a } t('3')", "Neg", "str"),
    ("function t(a) { return +a } t(true)", "Plus", "bool"),
    ("function t(a) { return ~a } t(1.5)", "BitNot", "num"),
    ("function t(a) { a++; return a } t(1); t(0.5)", "Inc", "int|num"),
    ("function t(a) { a--; return a } t('7')", "Dec", "str"),
    ("function t(o) { return o.x } t({ x: 1 })", "GetProp", "obj (shape N)"),
    ("function t(o) { o.x = 1 } t({})", "SetProp", "obj (shape N)"),
    ("function t(o, k) { return o[k] } t([1], 0)", "GetElem", "arr, int"),
    ("function t(o, k) { o[k] = 1 } t({}, 'k')", "SetElem", "obj, str"),
    ("function t(f) { return f() } t(Math.abs)", "Call", "fn"),
    ("function t(s) { return s.charAt(0) } t('ab')", "CallMethod", "fn"),
    ("function t(F) { return new F() } t(Object)", "New", "fn"),
];

/// The colors `op` shows inside function `t`, with shape ids written `N`
/// (the ids depend on how many shapes the built-ins made first).
fn colors_of(vm: &Engine, op: &str) -> String {
    let t = vm.functions().iter().find(|(_, n)| n == "t").expect("function t").0;
    let colors = common::instructions(vm)
        .into_iter()
        .find(|(f, _, name, _)| *f == t && name == op)
        .unwrap_or_else(|| panic!("no {op} in t"))
        .3;
    match colors.split_once("(shape ") {
        Some((before, _)) => format!("{before}(shape N)"),
        None => colors,
    }
}

#[test]
fn each_instruction_records_its_colors() {
    for (src, op, want) in CASES {
        let (mut vm, _) = common::engine(Options::default());
        vm.run(src).unwrap_or_else(|e| panic!("{src}: {e}"));
        assert_eq!(colors_of(&vm, op), *want, "{src}");
    }
}

#[test]
fn every_instruction_with_feedback_has_a_case() {
    for info in TABLE.iter().filter(|i| i.feedback != Feedback::Zero) {
        assert!(CASES.iter().any(|c| c.1 == info.name), "no case for {}", info.name);
    }
}

#[test]
fn feedback_off_records_nothing() {
    let opts = Options { feedback: false, ..Options::default() };
    let (mut vm, _) = common::engine(opts);
    vm.run(CASES[0].0).expect("runs");
    assert_eq!(colors_of(&vm, "Add"), "");
}

#[test]
fn slot_feedback_api() {
    let (mut vm, _) = common::engine(Options::default());
    vm.run("function t(o) { return o.v } t({ v: 1 }); t({ w: 0, v: 2 }); t({ v: 3 })")
        .expect("runs");
    let t = vm.functions().iter().find(|(_, n)| n == "t").expect("t").0;
    let fb = vm.slot_feedback(t, 0);
    assert_eq!(fb.first, color::OBJECT);
    // `{ v }` and `{ w, v }` have different shapes; the third object
    // reuses the first one's.
    assert_eq!(fb.shapes.len(), 2);
}

#[test]
fn shapes_per_slot_are_capped() {
    let (mut vm, _) = common::engine(Options::default());
    vm.run(
        "function t(o) { return o.v }
         for (let i = 0; i < 10; i++) { const o = {}; o['k' + i] = i; o.v = i; t(o) }",
    )
    .expect("runs");
    let t = vm.functions().iter().find(|(_, n)| n == "t").expect("t").0;
    assert_eq!(vm.slot_feedback(t, 0).shapes.len(), prism_js::feedback::MAX_SHAPES);
}

#[test]
fn small_int_and_decimal_are_told_apart() {
    let cases = [
        ("0", "int"),
        ("-0", "num"),
        ("2147483647", "int"),
        ("-2147483648", "int"),
        ("2147483648", "num"),
        ("0.5", "num"),
        ("NaN", "num"),
        ("Infinity", "num"),
    ];
    for (n, want) in cases {
        let (mut vm, _) = common::engine(Options::default());
        vm.run(&format!("function t(a) {{ return -a }} t({n})")).expect("runs");
        assert_eq!(colors_of(&vm, "Neg"), want, "{n}");
    }
}

#[test]
fn colors_settle_after_warm_up() {
    let warm = prism_js::compiler::WARM_UP;
    // A decimal seen while `t` warms up is recorded.
    let (mut vm, _) = common::engine(Options::default());
    vm.run("function t(a) { return a - 1 } t(0.5); for (let i = 0; i < 20000; i++) t(i)")
        .expect("runs");
    assert_eq!(colors_of(&vm, "Sub"), "int|num, int");
    // One seen only after `t` has run WARM_UP times is not: by then Glow
    // has stopped recording, so hot code skips the work.
    let (mut vm, _) = common::engine(Options::default());
    vm.run(&format!(
        "function t(a) {{ return a - 1 }} for (let i = 0; i < {warm}; i++) t(i); t(0.5)"
    ))
    .expect("runs");
    assert_eq!(colors_of(&vm, "Sub"), "int, int");
    // The same goes for loop turns inside one call.
    let (mut vm, _) = common::engine(Options::default());
    vm.run(&format!(
        "function t() {{ let s = 0; for (let i = 0; i < {warm} + 5; i++) s = s - (i < {warm} ? 1 : 0.5); return s }} t()"
    ))
    .expect("runs");
    assert_eq!(colors_of(&vm, "Sub"), "int, int");
}

#[test]
fn colors_settle_early_once_all_code_has_run() {
    let step = prism_js::compiler::SETTLE_STEP;
    // Every instruction of `t` has run after SETTLE_STEP calls, so its
    // colors settle there and a later decimal is not recorded.
    let (mut vm, _) = common::engine(Options::default());
    vm.run(&format!(
        "function t(a) {{ return a - 1 }} for (let i = 0; i < {step} + 500; i++) t(i); t(0.5)"
    ))
    .expect("runs");
    assert_eq!(colors_of(&vm, "Sub"), "int, int");
    // Here one branch has never run, so `t` keeps warming up.
    let (mut vm, _) = common::engine(Options::default());
    vm.run(&format!(
        "function t(a, s) {{ if (s) return a * 2; return a - 1 }}
         for (let i = 0; i < {step} + 500; i++) t(i, false); t(0.5, false)"
    ))
    .expect("runs");
    assert_eq!(colors_of(&vm, "Sub"), "int|num, int");
}
