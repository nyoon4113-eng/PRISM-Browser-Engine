// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The disassembler: prints bytecode for people to read, with the type
//! colors each instruction has recorded so far.

use crate::compiler::Func;
use crate::engine::Engine;
use crate::ops::{Feedback, Op, Operand, TABLE};
use crate::value::color;
use std::fmt::Write;

impl Engine {
    /// Prints every function compiled so far. After a run, instructions
    /// that record Rainbow typing show their colors after a `;`.
    pub fn disassemble(&self) -> String {
        let mut out = String::new();
        for f in &self.funcs {
            self.disassemble_func(f, &mut out);
        }
        out
    }

    fn disassemble_func(&self, f: &Func, out: &mut String) {
        let name = if f.name.is_empty() {
            "(anonymous)"
        } else {
            &f.name
        };
        let _ = writeln!(
            out,
            "function {name} (id {}, line {}): {} params, {} registers",
            f.id, f.line, f.params, f.regs
        );
        let mut pc = 0;
        while pc < f.code.len() {
            let start = pc;
            let op = f.code[pc];
            let info = &TABLE[op as usize];
            pc += 1;
            let mut args = Vec::new();
            let mut slot = None;
            for kind in info.operands {
                let b = &f.code[pc..];
                pc += kind.size();
                match kind {
                    Operand::Reg => args.push(format!("r{}", b[0])),
                    Operand::Count => args.push(b[0].to_string()),
                    Operand::Small => args.push((b[0] as i8).to_string()),
                    Operand::Idx => {
                        let k = u16::from_le_bytes([b[0], b[1]]) as usize;
                        args.push(if op == Op::LoadNum as u8 {
                            crate::convert::num_to_string(f.nums[k])
                        } else if op == Op::Closure as u8 {
                            format!("<function {}>", f.funcs[k].id)
                        } else {
                            format!("{:?}", self.heap.atom_text(f.atoms[k]))
                        });
                    }
                    Operand::Fb => slot = Some(u16::from_le_bytes([b[0], b[1]]) as usize),
                    Operand::Jmp => {
                        let off = i32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                        args.push(format!("-> {}", start as i64 + off as i64));
                    }
                }
            }
            let mut line = format!("  {start:4}  {:<14}{}", info.name, args.join(", "));
            if let Some(s) = slot {
                let fb = self.slot_feedback(f.id, s);
                let mut colors = color::describe(fb.first);
                if info.feedback == Feedback::Two {
                    colors = format!("{colors}, {}", color::describe(fb.second));
                }
                if !fb.shapes.is_empty() {
                    let shapes: Vec<String> = fb.shapes.iter().map(|s| s.to_string()).collect();
                    colors = format!("{colors} (shape {})", shapes.join(" "));
                }
                if fb.first | fb.second != 0 {
                    line = format!("{line:<44}; {colors}");
                }
            }
            out.push_str(line.trim_end());
            out.push('\n');
        }
        for h in &f.handlers {
            let _ = writeln!(
                out,
                "  catch {}..{} -> {} (into r{})",
                h.start, h.end, h.target, h.reg
            );
        }
        out.push('\n');
    }
}
