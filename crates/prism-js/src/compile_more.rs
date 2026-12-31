// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The compiler's part for newer JavaScript: patterns, `...`, classes,
//! `for-of`, `?.`, and functions that pause.

use super::*;

impl Compiler<'_> {
    /// `this`, wherever the function around keeps it.
    pub(super) fn this(&mut self, dst: Option<u8>) -> R<u8> {
        let own = self.fns.iter().rev().find(|f| !f.f.arrow);
        if own.is_some_and(|f| f.f.derived) {
            return self.load_var("%this", dst);
        }
        let op = if self.c().f.strict || self.c().f.arrow { Op::LoadSelf } else { Op::LoadThis };
        self.simple(op, dst)
    }

    /// Adds `items` to the end of the array in `arr`.
    pub(super) fn push_all<'e>(
        &mut self,
        arr: u8,
        items: impl Iterator<Item = Option<&'e Expr>>,
    ) -> R<()> {
        for item in items {
            let m = self.mark();
            let (op, r) = match item {
                Some(Expr { kind: E::Spread(x), .. }) => (Op::PushAll, self.expr(x, None)?),
                Some(x) => (Op::Push, self.expr(x, None)?),
                None => (Op::Push, self.simple(Op::LoadHole, None)?),
            };
            self.emit(op, &[arr as i64, r as i64]);
            self.release(m);
        }
        Ok(())
    }

    /// What a call calls, and the register with its `this`, if it has one.
    pub(super) fn callee(&mut self, callee: &Expr, protect: bool) -> R<(u8, Option<u8>)> {
        Ok(match &callee.kind {
            E::Member(o, name) => {
                let o = self.operand(o, protect)?;
                let f = self.alloc()?;
                let a = self.name(name)?;
                self.line(callee.line);
                self.emit(Op::GetProp, &[f as i64, o as i64, a]);
                (f, Some(o))
            }
            E::Index(o, k) => {
                let o = self.operand(o, protect || k.assigns())?;
                let k = self.operand(k, protect)?;
                let f = self.alloc()?;
                self.emit(Op::GetElem, &[f as i64, o as i64, k as i64]);
                (f, Some(o))
            }
            E::Private(o, name) => {
                let o = self.operand(o, protect)?;
                let k = self.load_var(&format!("#{name}"), None)?;
                let f = self.alloc()?;
                self.emit(Op::GetElem, &[f as i64, o as i64, k as i64]);
                (f, Some(o))
            }
            E::Super(key) => {
                let (home, k, this) = self.super_place(key)?;
                let f = self.alloc()?;
                self.emit(Op::SuperGet, &[f as i64, home as i64, k as i64, this as i64]);
                (f, Some(this))
            }
            E::Ident(n) if matches!(self.resolve(n), Var::With(_)) => {
                let Var::With(object) = self.resolve(n) else { unreachable!() };
                let (f, this) = (self.alloc()?, self.alloc()?);
                self.emit(Op::LoadUndef, &[this as i64]);
                self.load_with(&object, n, f, Some(this))?;
                (f, Some(this))
            }
            E::Link(inner) => {
                let (f, this) = self.callee(inner, protect)?;
                self.link(f)?;
                (f, this)
            }
            // `(a?.b)()` keeps its `this`.
            E::Chain(inner) if matches!(inner.kind, E::Member(..)) => {
                let E::Member(o, name) = &inner.kind else { unreachable!() };
                self.c().chains.push(Vec::new());
                let (o2, f) = (self.alloc()?, self.alloc()?);
                self.expr(o, Some(o2))?;
                let a = self.name(name)?;
                self.emit(Op::GetProp, &[f as i64, o2 as i64, a]);
                self.end_chain(f, Op::LoadUndef);
                (f, Some(o2))
            }
            _ => (self.operand(callee, protect)?, None),
        })
    }

    /// Leaves the chain being compiled if `r` is null or undefined.
    pub(super) fn link(&mut self, r: u8) -> R<()> {
        let at = self.jump(Op::JmpNullish, &[r as i64]);
        match self.c().chains.last_mut() {
            Some(c) => c.push(at),
            None => return self.err("'?.' cannot stand here"),
        }
        Ok(())
    }

    /// Ends a chain whose value is in `d`. One that was left has the value
    /// `op` loads.
    pub(super) fn end_chain(&mut self, d: u8, op: Op) {
        let left = self.c().chains.pop().expect("a chain");
        if left.is_empty() {
            return;
        }
        let end = self.jump(Op::Jmp, &[]);
        left.into_iter().for_each(|at| self.patch(at));
        self.emit(op, &[d as i64]);
        self.patch(end);
    }

    pub(super) fn delete(&mut self, x: &Expr, dst: Option<u8>) -> R<u8> {
        let d = self.target(dst)?;
        let m = self.mark();
        match &x.kind {
            E::Chain(inner) => {
                self.c().chains.push(Vec::new());
                self.delete(inner, Some(d))?;
                self.end_chain(d, Op::LoadTrue);
            }
            E::Member(..) | E::Index(..) => {
                let (o, k) = match &x.kind {
                    E::Member(o, name) => {
                        let (o, k) = (self.operand(o, false)?, self.alloc()?);
                        let a = self.name(name)?;
                        self.emit(Op::LoadStr, &[k as i64, a]);
                        (o, k)
                    }
                    E::Index(o, k) => (self.operand(o, k.assigns())?, self.expr(k, None)?),
                    _ => unreachable!("matched above"),
                };
                self.emit(Op::Delete, &[d as i64, o as i64, k as i64]);
            }
            E::Ident(n) => match self.resolve(n) {
                Var::With(object) => {
                    let (o, missing) = self.look_in(&object, n)?;
                    let k = self.alloc()?;
                    let a = self.name(n)?;
                    self.emit(Op::LoadStr, &[k as i64, a]);
                    self.emit(Op::Delete, &[d as i64, o as i64, k as i64]);
                    let end = self.jump(Op::Jmp, &[]);
                    self.patch(missing);
                    self.emit(Op::LoadFalse, &[d as i64]);
                    self.patch(end);
                }
                Var::Global => {
                    let (o, k) = (self.alloc()?, self.alloc()?);
                    let (g, a) = (self.name("globalThis")?, self.name(n)?);
                    self.emit(Op::GetGlobal, &[o as i64, g]);
                    self.emit(Op::LoadStr, &[k as i64, a]);
                    self.emit(Op::Delete, &[d as i64, o as i64, k as i64]);
                }
                _ => {
                    self.emit(Op::LoadFalse, &[d as i64]);
                }
            },
            _ => {
                self.expr(x, None)?;
                self.emit(Op::LoadTrue, &[d as i64]);
            }
        }
        self.release(m);
        Ok(d)
    }

    pub(super) fn tagged(
        &mut self,
        f: &Expr,
        pieces: &Pieces,
        exprs: &[Expr],
        dst: Option<u8>,
    ) -> R<u8> {
        let d = self.target(dst)?;
        let m = self.mark();
        let (f, this) = self.callee(f, exprs.iter().any(Expr::assigns))?;
        let list = self.alloc()?;
        let t = self.alloc()?;
        let c = self.c();
        let n = c.f.tagged.len();
        c.f.tagged.push(pieces.clone());
        self.emit(Op::NewArray, &[list as i64]);
        self.emit(Op::Template, &[t as i64, n as i64]);
        self.emit(Op::Push, &[list as i64, t as i64]);
        self.push_all(list, exprs.iter().map(Some))?;
        let this = match this {
            Some(o) => o,
            None => self.simple(Op::LoadUndef, None)?,
        };
        self.emit(Op::CallSpread, &[d as i64, f as i64, this as i64, list as i64]);
        self.release(m);
        Ok(d)
    }

    // ----- objects and patterns -----

    pub(super) fn object(&mut self, props: &[Prop], dst: Option<u8>) -> R<u8> {
        let d = self.target(dst)?;
        let m = self.mark();
        // `super` in a method is about this object: it gets a name of its own.
        let mut supers = false;
        for p in props {
            if let Prop::Value(_, Expr { kind: E::Func(f), .. })
            | Prop::Getter(_, Expr { kind: E::Func(f), .. })
            | Prop::Setter(_, Expr { kind: E::Func(f), .. }) = p
                && f.method
            {
                let home = print_of("%home");
                walk_fn(f, 0, &mut |n, _| supers |= n.has(home));
            }
        }
        if supers {
            self.hidden_scope(&["%home".into()]);
        }
        // A property's value may read what `d` held.
        let obj = if dst.is_some() && !props.is_empty() { self.alloc()? } else { d };
        self.emit(Op::NewObject, &[obj as i64]);
        if supers {
            self.store_var("%home", obj, true)?;
        }
        for p in props {
            let pm = self.mark();
            match p {
                Prop::Spread(x) => {
                    let v = self.expr(x, None)?;
                    self.emit(Op::CopyProps, &[obj as i64, v as i64]);
                }
                Prop::Value(Key::Name(k), value) => {
                    let hint = String::from_utf16_lossy(k);
                    let v = self.alloc()?;
                    self.named_expr(value, Some(v), &hint)?;
                    let a = self.atom(k)?;
                    let proto =
                        hint == "__proto__" && !matches!(&value.kind, E::Func(f) if f.method);
                    let op = if proto { Op::SetProto } else { Op::InitProp };
                    self.emit(op, &[obj as i64, a, v as i64]);
                }
                Prop::Value(k, v) | Prop::Getter(k, v) | Prop::Setter(k, v) => {
                    let how = match p {
                        Prop::Value(..) => 0,
                        Prop::Getter(..) => 1,
                        _ => 2,
                    };
                    let (kr, hint) = self.key(k)?;
                    let f = self.alloc()?;
                    self.named_expr(v, Some(f), &hint)?;
                    self.emit(Op::Define, &[obj as i64, kr as i64, f as i64, how | 4]);
                }
            }
            self.release(pm);
        }
        self.copy_to(obj, Some(d))?;
        if supers {
            self.c().blocks.pop();
            self.emit(Op::PopScope, &[]);
        }
        self.release(m);
        Ok(d)
    }

    /// Opens a scope for names scripts cannot write.
    fn hidden_scope(&mut self, names: &[String]) {
        let mark = self.mark();
        self.emit(Op::PushScope, &[names.len() as i64]);
        let bindings = names.iter().enumerate().map(|(i, n)| Binding {
            name: n.clone(),
            loc: Loc::Slot(i as u16),
            kind: DeclKind::Var,
            declared: Cell::new(true),
        });
        let bindings = bindings.collect();
        let withs = self.withs();
        let block = Block { bindings, runtime: true, always_check: false, mark, withs };
        self.c().blocks.push(Rc::new(block));
    }

    /// A property's key in a register, and its name for functions.
    fn key(&mut self, k: &Key) -> R<(u8, String)> {
        let r = self.alloc()?;
        Ok(match k {
            Key::Name(k) => {
                let a = self.atom(k)?;
                self.emit(Op::LoadStr, &[r as i64, a]);
                (r, String::from_utf16_lossy(k))
            }
            Key::Computed(k) => {
                self.expr(k, Some(r))?;
                self.emit(Op::ToKey, &[r as i64, r as i64]);
                (r, String::new())
            }
            Key::Private(n) => (self.load_var(&format!("#{n}"), Some(r))?, format!("#{n}")),
        })
    }

    /// Sets a name or a pattern of names to the value in `src`. `init` is
    /// true for a `let`, `const` or `catch` that makes them.
    pub(super) fn bind(&mut self, target: &Expr, src: u8, init: bool) -> R<()> {
        let m = self.mark();
        match &target.kind {
            E::Ident(n) => self.store_var(n, src, init)?,
            E::Assign(AssignOp::Plain, t, value) => {
                let v = self.alloc()?;
                self.emit(Op::Mov, &[v as i64, src as i64]);
                let skip = self.jump(Op::JmpDefined, &[v as i64]);
                let hint = if let E::Ident(n) = &t.kind { n.as_str() } else { "" };
                self.named_expr(value, Some(v), hint)?;
                self.patch(skip);
                self.bind(t, v, init)?;
            }
            E::Array(items) => {
                let it = self.alloc()?;
                self.emit(Op::GetIter, &[it as i64, src as i64, 0]);
                for item in items {
                    let im = self.mark();
                    let v = self.alloc()?;
                    match item {
                        Some(Expr { kind: E::Spread(t), .. }) => {
                            self.emit(Op::NewArray, &[v as i64]);
                            self.emit(Op::PushAll, &[v as i64, it as i64]);
                            self.bind(t, v, init)?;
                        }
                        other => {
                            self.emit(Op::IterTake, &[v as i64, it as i64]);
                            if let Some(t) = other {
                                self.bind(t, v, init)?;
                            }
                        }
                    }
                    self.release(im);
                }
                self.emit(Op::IterClose, &[it as i64, it as i64]);
            }
            E::Object(props) => {
                self.emit(Op::NeedObject, &[src as i64]);
                let rest = matches!(props.last(), Some(Prop::Spread(_)));
                let taken = if rest { Some(self.simple(Op::NewArray, None)?) } else { None };
                for p in props {
                    let pm = self.mark();
                    let v = self.alloc()?;
                    match p {
                        Prop::Value(Key::Name(k), t)
                            if taken.is_none() && crate::convert::array_index(k).is_none() =>
                        {
                            let a = self.atom(k)?;
                            self.emit(Op::GetProp, &[v as i64, src as i64, a]);
                            self.bind(t, v, init)?;
                        }
                        Prop::Value(k, t) => {
                            let (kr, _) = self.key(k)?;
                            if let Some(list) = taken {
                                self.emit(Op::Push, &[list as i64, kr as i64]);
                            }
                            self.emit(Op::GetElem, &[v as i64, src as i64, kr as i64]);
                            self.bind(t, v, init)?;
                        }
                        Prop::Spread(t) => {
                            let Some(list) = taken else {
                                return self.err("'...' must come last in a pattern");
                            };
                            self.emit(Op::RestProps, &[v as i64, src as i64, list as i64]);
                            self.bind(t, v, init)?;
                        }
                        _ => return self.err("invalid pattern"),
                    }
                    self.release(pm);
                }
            }
            _ => {
                let place = self.place(target, false)?;
                self.write_place(&place, src)?;
            }
        }
        self.release(m);
        Ok(())
    }

    // ----- loops -----

    pub(super) fn for_each(
        &mut self,
        how: Each,
        kind: Option<DeclKind>,
        target: &Expr,
        value: &Expr,
        body: &Stmt,
    ) -> R<()> {
        let m = self.mark();
        let it = self.alloc()?;
        self.expr(value, Some(it))?;
        let iter = match how {
            Each::Of => 0,
            Each::In => 1,
            Each::AwaitOf => 2,
        };
        self.emit(Op::GetIter, &[it as i64, it as i64, iter]);
        self.push_jumps(true, true);
        // Leaving a `for-of` early tells what it loops over.
        let closes = how != Each::In;
        let (env, state, val) = (self.alloc()?, self.alloc()?, self.alloc()?);
        self.emit(Op::GetEnv, &[env as i64]);
        if closes {
            let (exits, entries) = (Vec::new(), Vec::new());
            self.c().finallys.push(FinallyCtx { kind: state, val, exits, entries });
            let depth = self.c().finallys.len();
            self.c().jumps.last_mut().expect("this loop").turn_finallys = depth;
        }
        let top = self.pc();
        let v = self.alloc()?;
        let end = if how == Each::AwaitOf {
            let t = self.alloc()?;
            self.emit(Op::LoadUndef, &[t as i64]);
            self.emit(Op::Delegate, &[v as i64, it as i64, t as i64, 0]);
            self.wait(v, v)?;
            self.emit(Op::NeedObject, &[v as i64]);
            let (done, value) = (self.name("done")?, self.name("value")?);
            self.emit(Op::GetProp, &[t as i64, v as i64, done]);
            let end = self.jump(Op::JmpTrue, &[t as i64]);
            self.emit(Op::GetProp, &[v as i64, v as i64, value]);
            end
        } else {
            self.jump(Op::IterNext, &[v as i64, it as i64])
        };
        let start = self.pc();
        let mut names = Vec::new();
        let lexical = kind.filter(|k| *k != DeclKind::Var);
        if let Some(k) = lexical {
            pattern_names(target, &mut names);
            let names = names.into_iter().map(|n| (n, k)).collect();
            self.enter_block(&[], names, Vec::new(), false)?;
        }
        self.bind(target, v, lexical.is_some())?;
        self.stmt(body)?;
        if lexical.is_some() {
            self.exit_block();
        }
        let stop = self.pc();
        self.patch_continues();
        self.jump_back(Op::Jmp, &[], top);
        if closes {
            let target = self.pc() as u32;
            let (start, end) = (start as u32, stop as u32);
            self.c().f.handlers.push(Handler { start, end, target, reg: val });
            self.emit(Op::LoadInt, &[state as i64, 1]);
            let f = self.c().finallys.pop().expect("this loop");
            f.entries.into_iter().for_each(|at| self.patch(at));
            self.emit(Op::SetEnv, &[env as i64]);
            self.emit(Op::IterClose, &[it as i64, state as i64]);
            let t = self.alloc()?;
            for (k, exit) in f.exits.iter().enumerate() {
                self.emit(Op::LoadInt, &[t as i64, 2 + k as i64]);
                self.emit(Op::StrictNe, &[t as i64, state as i64, t as i64]);
                let skip = self.jump(Op::JmpTrue, &[t as i64]);
                self.exit(*exit, Some(val))?;
                self.patch(skip);
            }
            self.emit(Op::Throw, &[val as i64]);
        }
        self.patch(end);
        self.pop_jumps();
        self.release(m);
        Ok(())
    }

    // ----- functions that pause -----

    /// Waits for the promise in `src` and puts what it gives in `dst`.
    pub(super) fn wait(&mut self, src: u8, dst: u8) -> R<()> {
        match self.c().f.kind {
            FnKind::Async => {
                self.emit(Op::Await, &[dst as i64, src as i64]);
            }
            FnKind::AsyncGenerator => {
                let m = self.mark();
                let how = self.alloc()?;
                self.emit(Op::Yield, &[dst as i64, src as i64, how as i64, 1]);
                self.release(m);
            }
            _ => return self.err("'await' outside an async function"),
        }
        Ok(())
    }

    /// Gives `src` to whoever runs the generator, and puts what they send
    /// back in `dst`. They may also say to return.
    pub(super) fn pause(&mut self, src: u8, dst: u8, what: i64) -> R<()> {
        if !matches!(self.c().f.kind, FnKind::Generator | FnKind::AsyncGenerator) {
            return self.err("'yield' outside a generator");
        }
        let m = self.mark();
        let how = self.alloc()?;
        self.emit(Op::Yield, &[dst as i64, src as i64, how as i64, what]);
        let go_on = self.jump(Op::JmpFalse, &[how as i64]);
        self.exit(Exit::Return, Some(dst))?;
        self.patch(go_on);
        self.release(m);
        Ok(())
    }

    /// `yield* value`: passes on everything another generator gives, and
    /// everything sent to this one.
    pub(super) fn yield_all(&mut self, value: &Expr, dst: Option<u8>) -> R<u8> {
        let is_async = self.c().f.kind == FnKind::AsyncGenerator;
        let d = self.target(dst)?;
        let m = self.mark();
        let (it, got, how, r, t) =
            (self.alloc()?, self.alloc()?, self.alloc()?, self.alloc()?, self.alloc()?);
        self.expr(value, Some(it))?;
        self.emit(Op::GetIter, &[it as i64, it as i64, if is_async { 2 } else { 0 }]);
        self.emit(Op::LoadUndef, &[got as i64]);
        self.emit(Op::LoadInt, &[how as i64, 0]);
        let top = self.pc();
        self.emit(Op::DelegateBy, &[r as i64, it as i64, got as i64, how as i64]);
        if is_async {
            self.wait(r, r)?;
        }
        self.emit(Op::NeedObject, &[r as i64]);
        let (done, value) = (self.name("done")?, self.name("value")?);
        self.emit(Op::GetProp, &[t as i64, r as i64, done]);
        let end = self.jump(Op::JmpTrue, &[t as i64]);
        if is_async {
            self.emit(Op::GetProp, &[r as i64, r as i64, value]);
        }
        let what = if is_async { 3 } else { 2 };
        self.emit(Op::Yield, &[got as i64, r as i64, how as i64, what]);
        self.jump_back(Op::Jmp, &[], top);
        self.patch(end);
        self.emit(Op::GetProp, &[r as i64, r as i64, value]);
        // It was told to return, and did.
        self.emit(Op::LoadInt, &[t as i64, 1]);
        self.emit(Op::StrictEq, &[t as i64, how as i64, t as i64]);
        let go_on = self.jump(Op::JmpFalse, &[t as i64]);
        self.exit(Exit::Return, Some(r))?;
        self.patch(go_on);
        self.copy_to(r, Some(d))?;
        self.release(m);
        Ok(d)
    }

    // ----- classes -----

    /// `super.key`: the object to look above, the key, and `this`.
    pub(super) fn super_place(&mut self, key: &Key) -> R<(u8, u8, u8)> {
        let own = self.fns.iter().rev().find(|f| !f.f.arrow);
        let home = if own.is_some_and(|f| f.fixed) { "%class" } else { "%home" };
        if matches!(self.resolve(home), Var::Global) {
            return self.err("'super' outside a method");
        }
        let home = self.load_var(home, None)?;
        let (k, _) = self.key(key)?;
        Ok((home, k, self.this(None)?))
    }

    pub(super) fn super_call(&mut self, args: &[Expr], dst: Option<u8>) -> R<u8> {
        let own = self.fns.iter().rev().find(|f| !f.f.arrow);
        let Some((true, fields)) = own.map(|f| (f.f.derived, f.fields)) else {
            return self.err("'super()' outside the constructor of a class with a parent");
        };
        let d = self.target(dst)?;
        let m = self.mark();
        let class = self.load_var("%class", None)?;
        let new = self.load_var("%new", None)?;
        let list = self.alloc()?;
        self.emit(Op::NewArray, &[list as i64]);
        self.push_all(list, args.iter().map(Some))?;
        let made = self.alloc()?;
        self.emit(Op::SuperCall, &[made as i64, class as i64, list as i64, new as i64]);
        self.store_var("%this", made, true)?;
        // Until the end of the constructor `super()` may still be to come.
        for f in &self.fns {
            for b in f.blocks.iter().flat_map(|b| &b.bindings.list) {
                if b.name == "%this" {
                    b.declared.set(false);
                }
            }
        }
        if fields {
            self.run_fields()?;
        }
        self.copy_to(made, Some(d))?;
        self.release(m);
        Ok(d)
    }

    /// Gives `this` the fields of its class.
    pub(super) fn run_fields(&mut self) -> R<()> {
        let m = self.mark();
        let (f, this) = (self.load_var("%fields", None)?, self.this(None)?);
        let r = self.alloc()?;
        self.emit(Op::CallMethod, &[r as i64, f as i64, this as i64, 0, r as i64]);
        self.release(m);
        Ok(())
    }

    /// The body of the function that gives an object its fields.
    pub(super) fn set_fields(&mut self, list: &[(&Member, Option<String>)]) -> R<()> {
        for (m, computed) in list {
            let mark = self.mark();
            let this = self.simple(Op::LoadSelf, None)?;
            if let Part::Block(x) = &m.what {
                self.next_fixed = true;
                let (f, r) = (self.expr(x, None)?, self.alloc()?);
                self.emit(Op::CallMethod, &[r as i64, f as i64, this as i64, 0, r as i64]);
                self.release(mark);
                continue;
            }
            let (k, name) = match computed {
                Some(v) => (self.load_var(v, None)?, String::new()),
                None => self.key(&m.key)?,
            };
            let v = self.alloc()?;
            let how = match &m.what {
                Part::Field(Some(x)) => {
                    self.named_expr(x, Some(v), &name)?;
                    4
                }
                Part::Field(None) => {
                    self.emit(Op::LoadUndef, &[v as i64]);
                    4
                }
                // A private method: made once, with the class.
                what => {
                    let kind = part_kind(what);
                    self.load_var(&format!("%{kind}{name}"), Some(v))?;
                    kind
                }
            };
            self.emit(Op::Define, &[this as i64, k as i64, v as i64, how]);
            self.release(mark);
        }
        Ok(())
    }

    pub(super) fn class(&mut self, c: &Class, hint: &str, dst: Option<u8>) -> R<u8> {
        self.line(c.constructor.line);
        let d = self.target(dst)?;
        let m = self.mark();
        // Private methods are set on each object with its fields.
        let own_private = |m: &Member| {
            !m.fixed && matches!(m.key, Key::Private(_)) && !matches!(m.what, Part::Field(_))
        };
        let mut names: Vec<String> =
            ["%class", "%home", "%fields"].iter().map(|s| s.to_string()).collect();
        names.extend(c.name.clone());
        let mut private: Vec<&String> = c.private.iter().collect();
        private.sort();
        private.dedup();
        names.extend(private.iter().map(|n| format!("#{n}")));
        let (mut own, mut fixed): (Vec<(&Member, _)>, Vec<(&Member, _)>) = (Vec::new(), Vec::new());
        for (i, m) in c.members.iter().enumerate() {
            let computed = matches!(m.key, Key::Computed(_)).then(|| format!("%k{i}"));
            if own_private(m) {
                let Key::Private(n) = &m.key else { unreachable!() };
                names.push(format!("%{}#{n}", part_kind(&m.what)));
                own.insert(own.iter().take_while(|(m, _)| own_private(m)).count(), (m, None));
            } else if matches!(m.what, Part::Field(_) | Part::Block(_)) {
                names.extend(computed.clone());
                if m.fixed { &mut fixed } else { &mut own }.push((m, computed));
            }
        }
        self.hidden_scope(&names);
        for n in private {
            let r = self.alloc()?;
            let a = self.name(n)?;
            self.emit(Op::NewPrivate, &[r as i64, a]);
            self.store_var(&format!("#{n}"), r, true)?;
            self.release(r as u16);
        }
        let (class, home) = (self.alloc()?, self.alloc()?);
        let parent = match &c.parent {
            Some(p) => self.operand(p, false)?,
            None => self.simple(Op::LoadHole, None)?,
        };
        self.next_fields = !own.is_empty();
        let name = c.name.as_deref().unwrap_or(hint);
        self.closure(&c.constructor, name, true, Some(class))?;
        self.emit(Op::ClassUp, &[class as i64, home as i64, parent as i64]);
        self.store_var("%class", class, true)?;
        self.store_var("%home", home, true)?;
        if let Some(n) = &c.name {
            self.store_var(n, class, true)?;
        }
        for (i, m) in c.members.iter().enumerate() {
            let mark = self.mark();
            match &m.what {
                Part::Field(_) | Part::Block(_) => {
                    if let Key::Computed(_) = m.key {
                        let (k, _) = self.key(&m.key)?;
                        self.store_var(&format!("%k{i}"), k, true)?;
                    }
                }
                Part::Method(x) | Part::Getter(x) | Part::Setter(x) => {
                    let kind = part_kind(&m.what);
                    let (k, name) = self.key(&m.key)?;
                    let f = self.alloc()?;
                    self.next_fixed = m.fixed;
                    self.named_expr(x, Some(f), &name)?;
                    if own_private(m) {
                        self.store_var(&format!("%{kind}{name}"), f, true)?;
                    } else {
                        let on = if m.fixed { class } else { home };
                        self.emit(Op::Define, &[on as i64, k as i64, f as i64, kind]);
                    }
                }
            }
            self.release(mark);
        }
        for (list, fixed) in [(own, false), (fixed, true)] {
            if list.is_empty() {
                continue;
            }
            let mark = self.mark();
            let line = c.constructor.line;
            let f = Function { line, method: true, strict: true, ..Function::default() };
            self.next_fixed = fixed;
            let func = self.function(&f, Body::Fields(&list), "fields", false)?;
            let r = self.alloc()?;
            let k = self.c().f.funcs.len();
            self.c().f.funcs.push(func);
            self.emit(Op::Closure, &[r as i64, k as i64]);
            match fixed {
                false => self.store_var("%fields", r, true)?,
                true => {
                    self.emit(Op::CallMethod, &[r as i64, r as i64, class as i64, 0, r as i64]);
                }
            }
            self.release(mark);
        }
        self.c().blocks.pop();
        self.emit(Op::PopScope, &[]);
        self.copy_to(class, Some(d))?;
        self.release(m);
        Ok(d)
    }
}

/// How [`Op::Define`] sets a member: 0 for a method, 1 for a getter and 2
/// for a setter.
fn part_kind(p: &Part) -> i64 {
    match p {
        Part::Getter(_) => 1,
        Part::Setter(_) => 2,
        _ => 0,
    }
}
