// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The disassembler: prints bytecode for people to read, with the type
//! colors each instruction has recorded so far.

use crate::compiler::Func;
use crate::engine::Engine;
use crate::ops::{Feedback, Op, Operand, TABLE, WINDOW, read};
use crate::value::color;
use std::fmt::Write;

impl Engine {
    /// Prints every function compiled from scripts so far. After a run, instructions
    /// that record Rainbow typing show their colors after a `;`.
    pub fn disassemble(&self) -> String {
        let mut out = String::new();
        for f in self.funcs[self.library_end as usize..].iter().filter(|f| !f.library) {
            self.disassemble_func(f, &mut out);
        }
        out
    }

    fn disassemble_func(&self, f: &Func, out: &mut String) {
        let name = if f.name.is_empty() { "(anonymous)" } else { &f.name };
        let _ = writeln!(
            out,
            "function {name} (id {}, line {}): {} params, {} registers",
            self.script_id(f),
            f.line,
            f.params,
            f.regs
        );
        // Number constants sit in registers right after the parameters.
        if !f.consts.is_empty() {
            let list: Vec<_> = f
                .consts
                .iter()
                .enumerate()
                .map(|(k, c)| {
                    format!(
                        "r{} = {}",
                        f.params as usize + k,
                        crate::convert::num_to_string(c.as_num())
                    )
                })
                .collect();
            let _ = writeln!(out, "  constants: {}", list.join(", "));
        }
        let mut pc = 0;
        while pc + WINDOW < f.code.len() {
            let start = pc;
            let (op, operands, next) = read(&f.code, pc);
            pc = next;
            let info = &TABLE[op];
            let mut args = Vec::new();
            let mut slot = None;
            for (kind, n) in operands {
                match kind {
                    Operand::Reg => args.push(format!("r{n}")),
                    Operand::Count | Operand::Small | Operand::Wide => args.push(n.to_string()),
                    Operand::Idx if op == Op::LoadNum as usize => {
                        args.push(crate::convert::num_to_string(f.nums[n as usize]))
                    }
                    Operand::Idx if op == Op::Closure as usize => {
                        args.push(format!("<function {}>", self.script_id(&f.funcs[n as usize])))
                    }
                    Operand::Idx => {
                        args.push(format!("{:?}", self.heap.atom_text(f.atoms[n as usize])))
                    }
                    Operand::Fb => slot = Some(n as usize),
                    Operand::Jmp => args.push(format!("-> {}", start as i64 + n)),
                }
            }
            let mut line = format!("  {start:4}  {:<14}{}", info.name, args.join(", "));
            if let Some(s) = slot {
                let fb = self.slot_feedback(self.script_id(f), s);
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
            let _ =
                writeln!(out, "  catch {}..{} -> {} (into r{})", h.start, h.end, h.target, h.reg);
        }
        out.push('\n');
    }
}
