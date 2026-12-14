// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The compiler's output for small functions, as students will read it.
//! If a change to the compiler changes these, check the new bytecode by
//! hand before updating the expected text.

mod common;

use prism_js::Options;

/// The disassembly of the function called `name`, after running `src`.
fn bytecode(src: &str, name: &str) -> String {
    let (mut vm, _) = common::engine(Options::default());
    vm.run(src).expect("runs");
    let all = vm.disassemble();
    let start = all
        .find(&format!("function {name} "))
        .unwrap_or_else(|| panic!("no function {name}"));
    let rest = &all[start..];
    rest[..rest.find("\n\n").unwrap_or(rest.len())].to_string()
}

#[test]
fn a_loop_uses_registers_in_place() {
    let src = "function count(n) {\n  let s = 0;\n  for (let i = 0; i < n; i++) s += i;\n  return s;\n}\ncount(3);";
    assert_eq!(
        bytecode(src, "count"),
        "\
function count (id 1, line 1): 1 params, 4 registers
     0  LoadInt       r1, 0
     3  LoadInt       r2, 0
     6  Jmp           -> 22
    11  Add           r1, r1, r2            ; int, int
    17  Inc           r2, r2                ; int
    22  Lt            r3, r2, r0            ; int, int
    28  JmpTrue       r3, -> 11
    34  Ret           r1
    36  LoadUndef     r2
    38  Ret           r2"
    );
}

#[test]
fn a_captured_variable_lives_in_a_scope_slot() {
    let src = "function counter() {\n  let c = 0;\n  return () => ++c;\n}\ncounter()();";
    assert_eq!(
        bytecode(src, "counter"),
        "\
function counter (id 1, line 1): 0 params, 1 registers
     0  PushScope     1
     2  LoadInt       r0, 0
     5  SetSlot       r0, 0, 0
     9  Closure       r0, <function 2>
    13  Ret           r0
    15  LoadUndef     r0
    17  Ret           r0"
    );
}

#[test]
fn try_catch_has_a_handler_table() {
    let src =
        "function safe(o) {\n  try { return o.x; } catch (e) { return 'none'; }\n}\nsafe(null);";
    assert_eq!(
        bytecode(src, "safe"),
        "\
function safe (id 1, line 1): 1 params, 4 registers
     0  GetEnv        r1
     2  GetProp       r2, r0, \"x\"           ; nullish
     9  Ret           r2
    11  Jmp           -> 24
    16  SetEnv        r1
    18  LoadStr       r3, \"none\"
    22  Ret           r3
    24  LoadUndef     r1
    26  Ret           r1
  catch 2..11 -> 16 (into r2)"
    );
}

#[test]
fn every_instruction_is_documented() {
    for info in prism_js::ops::TABLE {
        assert!(!info.doc.trim().is_empty(), "{} has no doc", info.name);
    }
}
