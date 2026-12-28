//! Statements and control flow.
use crate::function::{Loop, Lowering, Mode};
use crate::place::Change;
use rose_hir::{Block, Expr, LocalId, Stmt, Type};
use rose_source::Span;

impl Lowering<'_, '_> {
    pub fn block(&mut self, block: &Block) {
        let slots = block.locals.iter().map(|&l| self.local_slot(l)).collect();
        self.scopes.push(slots);
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
        self.close_scope();
    }

    pub fn close_scope(&mut self) {
        for slot in self.scopes.pop().unwrap_or_default() {
            self.clear(&slot);
        }
    }

    pub fn stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Let { local, value } => {
                let v = self.value(value);
                let slot = self.local_slot(*local);
                let old = self.load(&slot.pointer);
                self.release(&old, &slot.ty);
                self.store(&v, &slot.pointer);
            }
            Stmt::Assign { place, value } => {
                self.change(place, Change::Assign(value), value.span);
            }
            Stmt::Push { place, value } => {
                self.change(place, Change::Push(value), value.span);
            }
            Stmt::Remove { place, key } => {
                self.change(place, Change::Remove(key), key.span);
            }
            Stmt::Expr(e) => {
                let v = self.value(e);
                self.release(&v, &e.ty);
            }
            Stmt::Return(value) => {
                let v = value.as_ref().map_or("0".to_string(), |e| self.value(e));
                let result = if self.mode == Mode::Normal { v } else { "0".into() };
                self.exit(&result);
            }
            Stmt::Fail(e) => {
                let v = self.value(e);
                self.propagate(&v, &e.ty, e.span);
            }
            Stmt::If { cond, then, otherwise } => {
                let c = self.value(cond);
                let (yes, no, done) = (self.body.label("then"), self.body.label("else"), self.body.label("endif"));
                self.body.branch_nonzero(&c, &yes, &no);
                self.body.start(&yes);
                self.block(then);
                self.body.jump(&done);
                self.body.start(&no);
                self.block(otherwise);
                self.body.jump(&done);
                self.body.start(&done);
            }
            Stmt::While { cond, body } => {
                let (head, inside, done) = (self.body.label("while"), self.body.label("body"), self.body.label("done"));
                self.body.jump(&head);
                self.body.start(&head);
                let c = self.value(cond);
                self.body.branch_nonzero(&c, &inside, &done);
                self.body.start(&inside);
                self.loop_body(body, &head, &done);
                self.body.jump(&head);
                self.body.start(&done);
            }
            Stmt::ForRange { var, start, end, body } => self.for_range(*var, start, end, body),
            Stmt::ForList { var, list, body } => self.for_list(*var, list, body),
            Stmt::Break | Stmt::Continue => {
                let Some(target) = self.loops.last() else { return };
                let label = if matches!(stmt, Stmt::Break) { target.done.clone() } else { target.next.clone() };
                let inside: Vec<_> = self.scopes[target.depth..].iter().flatten().cloned().collect();
                // A `match` value can jump out in the middle of an expression.
                let alive: Vec<_> = self.temps.iter().skip(target.temps).cloned().collect();
                for (value, ty) in alive {
                    self.release(&value, &ty);
                }
                for slot in inside {
                    self.clear(&slot);
                }
                self.body.terminate(&format!("br label %{label}"));
            }
            Stmt::MatchUnion { subject, arms } => self.match_union(subject, arms),
            Stmt::MatchOptional { subject, binding, some, none } => self.match_optional(subject, *binding, some, none),
            Stmt::MatchResult { call, ok, success, arms } => self.match_result(call, *ok, success, arms),
            Stmt::MatchLiteral { subject, arms, default } => self.match_literal(subject, arms, default),
            Stmt::Parallel(tasks) => self.parallel(tasks),
            Stmt::Expect { cond, span } => self.expect(cond, *span),
            Stmt::ExpectFails { call, variant, span } => self.expect_fails(call, *variant, *span),
        }
    }

    fn loop_body(&mut self, body: &Block, next: &str, done: &str) {
        self.loops.push(Loop {
            next: next.to_string(),
            done: done.to_string(),
            depth: self.scopes.len(),
            temps: self.temps.len(),
        });
        self.block(body);
        self.loops.pop();
    }

    fn for_range(&mut self, var: LocalId, start: &Expr, end: &Expr, body: &Block) {
        let from = self.value(start);
        let to = self.value(end);
        let counter = self.body.alloca();
        self.store(&from, &counter);
        let (head, inside, next, done) =
            (self.body.label("for"), self.body.label("body"), self.body.label("next"), self.body.label("done"));
        self.body.jump(&head);
        self.body.start(&head);
        let i = self.load(&counter);
        let more = self.body.value(format!("icmp slt i64 {i}, {to}"));
        self.body.branch(&more, &inside, &done);
        self.body.start(&inside);
        let slot = self.local_slot(var);
        self.store(&i, &slot.pointer);
        self.loop_body(body, &next, &done);
        self.body.jump(&next);
        self.body.start(&next);
        let i = self.load(&counter);
        let after = self.body.value(format!("add i64 {i}, 1"));
        self.store(&after, &counter);
        self.body.jump(&head);
        self.body.start(&done);
    }

    fn for_list(&mut self, var: LocalId, list: &Expr, body: &Block) {
        // The loop holds its own reference, so mutating the variable copies it.
        self.scopes.push(Vec::new());
        let held = self.hidden(&list.ty);
        let v = self.value(list);
        self.store(&v, &held.pointer);
        let counter = self.body.alloca();
        self.store("0", &counter);
        let item = self.local_slot(var);
        let (head, inside, next, done) =
            (self.body.label("for"), self.body.label("body"), self.body.label("next"), self.body.label("done"));
        self.body.jump(&head);
        self.body.start(&head);
        let i = self.load(&counter);
        let length_at = self.field_pointer(&v, 0, 1);
        let length = self.load(&length_at);
        let more = self.body.value(format!("icmp slt i64 {i}, {length}"));
        self.body.branch(&more, &inside, &done);
        self.body.start(&inside);
        // List layout: count, length, capacity, items.
        let items_at = self.field_pointer(&v, 2, 1);
        let items = self.body.value(format!("load ptr, ptr {items_at}"));
        let at = self.body.value(format!("getelementptr i64, ptr {items}, i64 {i}"));
        let element = self.load(&at);
        self.retain(&element, &item.ty);
        self.store(&element, &item.pointer);
        // The item dies with the iteration, also on `break`.
        self.scopes.push(vec![item.clone()]);
        self.loops.push(Loop {
            next: next.clone(),
            done: done.clone(),
            depth: self.scopes.len() - 1,
            temps: self.temps.len(),
        });
        self.block(body);
        self.loops.pop();
        self.scopes.pop();
        self.body.jump(&next);
        self.body.start(&next);
        self.clear(&item);
        let i = self.load(&counter);
        let after = self.body.value(format!("add i64 {i}, 1"));
        self.store(&after, &counter);
        self.body.jump(&head);
        self.body.start(&done);
        self.close_scope();
    }

    fn expect(&mut self, cond: &Expr, span: Span) {
        let c = self.value(cond);
        let (ok, bad) = (self.body.label("ok"), self.body.label("bad"));
        self.body.branch_nonzero(&c, &ok, &bad);
        self.body.start(&bad);
        self.test_failure("`expect` failed", span);
        self.body.jump(&ok);
        self.body.start(&ok);
    }

    fn test_failure(&mut self, message: &str, span: Span) {
        let message = self.emitter.module.cstring(message);
        let at = self.location(span);
        self.call_void("rose_test_fail", &[("ptr", &message), ("ptr", &at)]);
        self.exit("0");
    }

    fn expect_fails(&mut self, call: &Expr, variant: usize, span: Span) {
        let (result, error) = self.fallible(call);
        let (failed, passed, done) = (self.body.label("failed"), self.body.label("passed"), self.body.label("done"));
        self.body.branch_nonzero(&error, &failed, &passed);
        self.body.start(&passed);
        self.release(&result, &call.ty);
        self.test_failure("expected an error, but the call succeeded", span);
        self.body.jump(&done);
        self.body.start(&failed);
        let tag_at = self.field_pointer(&error, 0, 1);
        let tag = self.load(&tag_at);
        let right = self.body.value(format!("icmp eq i64 {tag}, {variant}"));
        let wrong = self.body.label("wrong");
        let same = self.body.label("same");
        self.body.branch(&right, &same, &wrong);
        self.body.start(&wrong);
        let ty = call.fails.clone().unwrap_or(Type::Unknown);
        self.propagate(&error, &ty, span);
        self.body.jump(&same);
        self.body.start(&same);
        self.release(&error, &ty);
        self.body.jump(&done);
        self.body.start(&done);
    }
}
