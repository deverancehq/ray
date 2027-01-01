//! Statements and control flow.
use crate::function::{Loop, Lowering, Mode};
use crate::place::Change;
use ray_hir::{BinaryOp, Block, Expr, ExprKind, LocalId, Stmt, Type};
use ray_source::Span;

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

    fn count(&mut self, stmt: &Stmt) {
        let Some(cover) = self.emitter.cover else { return };
        if self.mode == Mode::Test {
            return;
        }
        // `break`, `continue` and a bare `return` have no place of their own.
        let span = match stmt {
            Stmt::Let { value, .. } | Stmt::Assign { value, .. } | Stmt::Push { value, .. } => value.span,
            Stmt::Remove { key, .. } => key.span,
            Stmt::Expr(e) | Stmt::Fail(e) | Stmt::Return(Some(e)) => e.span,
            Stmt::If { cond, .. } | Stmt::While { cond, .. } => cond.span,
            Stmt::ForRange { start, .. } => start.span,
            Stmt::ForList { list, .. } => list.span,
            Stmt::MatchUnion { subject, .. }
            | Stmt::MatchOptional { subject, .. }
            | Stmt::MatchLiteral { subject, .. } => subject.span,
            Stmt::MatchResult { call, .. } => call.span,
            _ => return,
        };
        if span == Span::default() {
            return;
        }
        if let Some((file, line)) = cover(span) {
            let hit = self.emitter.module.line_counter(&file, line);
            self.body.line(format!("store atomic i8 1, ptr {hit} unordered, align 1"));
        }
    }

    pub fn stmt(&mut self, stmt: &Stmt) {
        self.count(stmt);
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
                for temp in alive {
                    self.release_temp(&temp);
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
        self.checkpoint();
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
        self.checkpoint();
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
        // `a and b` is both: each is checked, and the one that fails is shown.
        if let ExprKind::Binary { op: BinaryOp::And, left, right } = &cond.kind {
            self.expect(left, left.span);
            self.expect(right, right.span);
            return;
        }
        // A comparison shows what each side was.
        if let ExprKind::Binary { op, left, right } = &cond.kind {
            use ray_hir::BinaryOp::*;
            if matches!(op, Equal | NotEqual | Less | LessEqual | Greater | GreaterEqual) {
                let mark = self.temps.len();
                let l = self.value(left);
                self.push_temp(&l, &left.ty);
                let r = self.value(right);
                self.push_temp(&r, &right.ty);
                let c = self.binary(*op, &l, &r, &left.ty, cond.span);
                self.drop_temps(mark);
                let (ok, bad) = (self.body.label("ok"), self.body.label("bad"));
                self.body.branch_nonzero(&c, &ok, &bad);
                self.body.start(&bad);
                self.note("left", left, &l);
                self.note("right", right, &r);
                self.release(&l, &left.ty);
                self.release(&r, &right.ty);
                self.test_failure("`expect` failed", span);
                // The block after an exit still has to end somewhere.
                self.body.jump(&ok);
                self.body.start(&ok);
                self.release(&l, &left.ty);
                self.release(&r, &right.ty);
                return;
            }
        }
        let c = self.value(cond);
        let (ok, bad) = (self.body.label("ok"), self.body.label("bad"));
        self.body.branch_nonzero(&c, &ok, &bad);
        self.body.start(&bad);
        self.test_failure("`expect` failed", span);
        self.body.jump(&ok);
        self.body.start(&ok);
    }

    /// `path, line, column, length` of what is written at `span`, for a
    /// diagnostic of a test.
    fn place_of(&mut self, span: Span) -> (String, u32, u32, u32) {
        let Some(position) = self.emitter.position else {
            let at = (self.emitter.location)(span);
            let (path, line) = at.rsplit_once(':').unwrap_or((&at, "0"));
            let path = self.emitter.module.cstring(path);
            return (path, line.parse().unwrap_or(0), 0, 0);
        };
        let (path, line, column) = position(span);
        let (_, last, end) = position(Span { start: span.end, ..span });
        // What goes over several lines is marked to the end of the first.
        let length = if last == line { end.saturating_sub(column) } else { 200 };
        (self.emitter.module.cstring(&path), line, column, length)
    }

    pub(crate) fn place_args(&mut self, span: Span) -> [(&'static str, String); 4] {
        let (path, line, column, length) = self.place_of(span);
        [("ptr", path), ("i64", line.to_string()), ("i64", column.to_string()), ("i64", length.to_string())]
    }

    /// `= `total` is 7` under the next diagnostic.
    fn note(&mut self, fallback: &str, written: &Expr, value: &str) {
        // A literal is already in the line shown.
        use ExprKind as E;
        if matches!(written.kind, E::Integer(_) | E::Decimal(_) | E::Float(_) | E::Boolean(_) | E::Text(_) | E::None) {
            return;
        }
        let place = self.place_args(written.span);
        let fallback = self.emitter.module.cstring(fallback);
        let descriptor = self.emitter.descriptor(&written.ty);
        let mut args: Vec<(&str, &str)> = place.iter().map(|(t, v)| (*t, v.as_str())).collect();
        args.extend([("ptr", fallback.as_str()), ("i64", value), ("ptr", descriptor.as_str())]);
        self.call_void("ray_test_note", &args);
    }

    fn test_failure(&mut self, message: &str, span: Span) {
        let message = self.emitter.module.cstring(message);
        let place = self.place_args(span);
        let mut args = vec![("ptr", message.as_str())];
        args.extend(place.iter().map(|(t, v)| (*t, v.as_str())));
        self.call_void("ray_diagnose", &args);
        self.exit("0");
    }

    fn expect_fails(&mut self, call: &Expr, variant: usize, span: Span) {
        let (result, error) = self.fallible(call);
        let (failed, passed, done) = (self.body.label("failed"), self.body.label("passed"), self.body.label("done"));
        self.body.branch_nonzero(&error, &failed, &passed);
        self.body.start(&passed);
        if call.ty != Type::Unit {
            self.note("the result", call, &result);
        }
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
        let shown = Expr { ty: ty.clone(), ..call.clone() };
        self.note("the error", &shown, &error);
        self.release(&error, &ty);
        self.test_failure("the call failed with another error", span);
        self.body.jump(&same);
        self.body.start(&same);
        self.release(&error, &ty);
        self.body.jump(&done);
        self.body.start(&done);
    }
}
