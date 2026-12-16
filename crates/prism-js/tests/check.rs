// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ops::check` guards Glow's unchecked reads, so it must refuse bad code.

use prism_js::compiler::Func;
use prism_js::ops::{Op, WINDOW, check};

/// A function with `regs` registers and this code, padded like the compiler pads it.
fn func(regs: u16, code: &[u8]) -> Func {
    let mut code = code.to_vec();
    code.extend([0; WINDOW]);
    Func { regs, code, ..Func::default() }
}

fn jmp(off: i32) -> Vec<u8> {
    let mut code = vec![Op::Jmp as u8];
    code.extend(off.to_le_bytes());
    code
}

#[test]
fn good_code_passes() {
    check(&func(1, &[Op::LoadUndef as u8, 0, Op::Ret as u8, 0]));
    check(&func(0, &jmp(0)));
}

#[test]
#[should_panic(expected = "bad register")]
fn a_register_past_the_frame_fails() {
    check(&func(1, &[Op::Ret as u8, 1]));
}

#[test]
#[should_panic(expected = "bad jump target")]
fn a_jump_into_an_instruction_fails() {
    let mut code = vec![Op::LoadUndef as u8, 0];
    code.extend(jmp(-1));
    check(&func(1, &code));
}

#[test]
#[should_panic(expected = "bad jump target")]
fn a_jump_past_the_end_fails() {
    check(&func(0, &jmp(5)));
}

#[test]
#[should_panic(expected = "code runs off the end")]
fn code_must_end_on_a_stop() {
    check(&func(1, &[Op::LoadUndef as u8, 0]));
}
