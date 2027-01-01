//! Statements.
use super::context::FnContext;
use super::expr::{node, unknown};
use crate::types::repr;
use ray_hir::{Block, Builtin, Expr, ExprKind, LocalId, Stmt, Task, Type, TypeKind};
use ray_source::{Diagnostic, Label, Span};
use ray_syntax::ast::{self, StmtKind};

impl FnContext<'_, '_> {
    pub fn block(&mut self, block: &ast::Block) -> Block {
        self.open();
        let stmts = block.stmts.iter().filter_map(|s| self.stmt(s)).collect();
        Block { stmts, locals: self.close() }
    }

    pub(super) fn stmt(&mut self, s: &ast::Stmt) -> Option<Stmt> {
        Some(match &s.kind {
            StmtKind::Declare { mutable, name, name_span, ty, value } => {
                let stmt = self.declare_stmt(name, *name_span, *mutable, ty.as_ref(), value);
                self.note_declaration(&stmt, s.span.start);
                stmt
            }
            StmtKind::Assign { target, value } => {
                let stmt = self.assign_stmt(target, value);
                self.note_declaration(&stmt, s.span.start);
                stmt
            }
            StmtKind::Expr(e) => return self.expr_stmt(e),
            StmtKind::Return(value) => self.return_stmt(value.as_ref(), s.span),
            StmtKind::Fail(e) => {
                let Some(fails) = self.fails.clone() else {
                    self.env.report(
                        Diagnostic::error("error", s.span, "this function does not declare `fails`")
                            .help("add `fails ErrorType` to the signature"),
                    );
                    return None;
                };
                let expected = (!matches!(fails, Type::Unknown | Type::Never)).then_some(&fails);
                let error = self.expr(e, expected);
                if fails == Type::Never {
                    self.fails = Some(error.ty.clone());
                }
                Stmt::Fail(error)
            }
            StmtKind::If { cond, then, otherwise } => {
                let cond = self.expr(cond, Some(&Type::Boolean));
                let then = self.block(then);
                let otherwise = match otherwise {
                    Some(s) => match &s.kind {
                        StmtKind::Block(b) => self.block(b),
                        _ => {
                            self.open();
                            let stmts = self.stmt(s).into_iter().collect();
                            Block { stmts, locals: self.close() }
                        }
                    },
                    None => Block::default(),
                };
                Stmt::If { cond, then, otherwise }
            }
            StmtKind::Block(_) => return None,
            StmtKind::For { name, name_span, value, iterable, body } => {
                self.for_stmt((name, *name_span), value.as_ref(), iterable, body)
            }
            StmtKind::While { cond, body } => {
                let cond = self.expr(cond, Some(&Type::Boolean));
                self.loop_depth += 1;
                let body = self.block(body);
                self.loop_depth -= 1;
                Stmt::While { cond, body }
            }
            StmtKind::Break | StmtKind::Continue => {
                if self.loop_depth == 0 {
                    self.error("syntax", s.span, "only inside a loop");
                }
                if matches!(s.kind, StmtKind::Break) {
                    Stmt::Break
                } else {
                    Stmt::Continue
                }
            }
            StmtKind::Match { subject, arms } => return self.match_stmt(subject, arms, s.span),
            StmtKind::With(value) => Stmt::Expr(self.provide(value)),
            StmtKind::Parallel(block) => self.parallel(block),
            StmtKind::Expect { expr, fails } => return self.expect_stmt(expr, fails.as_ref(), s.span),
        })
    }

    fn note_declaration(&mut self, stmt: &Stmt, start: u32) {
        if let Stmt::Let { local, .. } = stmt {
            self.declared_by(*local, start);
        }
    }

    fn expr_stmt(&mut self, e: &ast::Expr) -> Option<Stmt> {
        if let Some(stmt) = self.mutation(e) {
            return Some(stmt);
        }
        if self.collecting.is_some() {
            return Some(self.element(e));
        }
        let is_call = match &e.kind {
            ast::ExprKind::Call { .. } => true,
            ast::ExprKind::Try { value, .. } => matches!(value.kind, ast::ExprKind::Call { .. }),
            // A handler whose call is not one was already reported.
            ast::ExprKind::Recover { .. } => true,
            _ => false,
        };
        let value = self.expr(e, None);
        if !is_call && value.ty != Type::Unknown {
            self.error("unused", e.span, "this expression does nothing");
        } else if !matches!(value.ty, Type::Unit | Type::Never | Type::Unknown) {
            self.env.report(
                Diagnostic::error("unused", e.span, "the result is not used")
                    .help("keep it, or discard it with `_ = ...`")
                    .fix(Span { end: e.span.start, ..e.span }, "_ = "),
            );
        }
        Some(Stmt::Expr(value))
    }

    fn return_stmt(&mut self, value: Option<&ast::Expr>, span: Span) -> Stmt {
        if self.ends_cases() {
            self.env.report(
                Diagnostic::error("type", span, "`return` here ends every case of the test, not only this one")
                    .help("the cases run in one loop: put the rest of the case in an `if` instead"),
            );
        }
        let ret = self.ret.clone();
        match value {
            // A lambda whose result is not known yet.
            Some(e) if ret == Type::Unknown => {
                let value = self.expr(e, None);
                self.ret = value.ty.clone();
                Stmt::Return(Some(value))
            }
            Some(e) => {
                if ret == Type::Unit {
                    // `return console.error(...)` leaves after the call.
                    let value = self.expr(e, None);
                    if !matches!(value.ty, Type::Unit | Type::Never | Type::Unknown) {
                        self.env.report(
                            Diagnostic::error("type", span, "this function returns nothing")
                                .help("declare the return type after `:`"),
                        );
                    }
                    return Stmt::Return(Some(value));
                }
                let before = self.env.diagnostics.len();
                let value = self.expr(e, Some(&ret));
                if let Some(at) = self.ret_span {
                    for d in &mut self.env.diagnostics[before..] {
                        if d.code == "type" && d.span == e.span {
                            d.secondary.push(Label { span: at, text: "because of this result type".into() });
                        }
                    }
                }
                Stmt::Return(Some(value))
            }
            None => {
                if ret != Type::Unit {
                    self.error("type", span, "missing the returned value");
                }
                Stmt::Return(None)
            }
        }
    }

    fn for_stmt(
        &mut self,
        (name, name_span): (&str, Span),
        second: Option<&(String, Span)>,
        iterable: &ast::Expr,
        body: &ast::Block,
    ) -> Stmt {
        let mut value = self.expr(iterable, None);
        // A text is walked as the list of its characters.
        if repr(self.env, &value.ty) == Type::Text {
            let span = value.span;
            let separator = node(ExprKind::Text(String::new()), Type::Text, span);
            let kind = ExprKind::Builtin { builtin: Builtin::TextSplit, args: vec![value, separator] };
            value = node(kind, Type::List(Box::new(Type::Text)), span);
        }
        if let Some(second) = second {
            return self.for_entries((name, name_span), second, value, body);
        }
        if self.is_channel(&value.ty) {
            return self.for_received((name, name_span), value, body);
        }
        // A set is walked as the list of its items.
        if let Type::Map(key, held) = repr(self.env, &value.ty) {
            if *held == Type::Never {
                let span = value.span;
                let kind = ExprKind::Builtin { builtin: Builtin::MapKeys, args: vec![value] };
                value = Expr { kind, ty: Type::List(key), fails: None, span };
            }
        }
        let item = match repr(self.env, &value.ty) {
            Type::List(item) => *item,
            Type::Unknown => Type::Unknown,
            _ => {
                self.env.report(
                    Diagnostic::error(
                        "type",
                        iterable.span,
                        "`for` iterates over a `List`, a `Set`, a `Text` or a `Channel`",
                    )
                    .help("for a `Map` use `for key, value in map`; for numbers, `range(0, n)`"),
                );
                Type::Unknown
            }
        };
        self.open();
        let var = self.declare(name, name_span, item, false, false);
        self.loop_depth += 1;
        let body = self.block(body);
        self.loop_depth -= 1;
        self.close();
        // Ranges do not need to build the list.
        match value.kind {
            ExprKind::Builtin { builtin: Builtin::Range, mut args, .. } if args.len() == 2 => {
                let end = args.pop().unwrap_or_else(|| unknown(value.span));
                let start = args.pop().unwrap_or_else(|| unknown(value.span));
                Stmt::ForRange { var, start, end, body }
            }
            kind => Stmt::ForList { var, list: Expr { kind, ..value }, body },
        }
    }

    /// `for key, value in map` walks the keys the map has when the loop starts.
    fn for_entries(
        &mut self,
        (name, name_span): (&str, Span),
        (second, second_span): &(String, Span),
        map: Expr,
        body: &ast::Block,
    ) -> Stmt {
        let span = map.span;
        if let Type::List(item) = repr(self.env, &map.ty) {
            return self.for_positions((name, name_span), (second, *second_span), map, *item, body);
        }
        let (key, item) = match repr(self.env, &map.ty) {
            Type::Map(key, item) if *item != Type::Never => (*key, *item),
            other => {
                if other != Type::Unknown {
                    self.error(
                        "type",
                        span,
                        "two names go with a `Map` or a `List`: `for key, value in map`, `for i, item in list`",
                    );
                }
                (Type::Unknown, Type::Unknown)
            }
        };
        self.open();
        let held = self.hidden("for map", map.ty.clone(), false);
        let read = |ty: Type, id| node(ExprKind::Local { id, moved: false }, ty, span);
        let keys = ExprKind::Builtin { builtin: Builtin::MapKeys, args: vec![read(map.ty.clone(), held)] };
        let keys = node(keys, Type::List(Box::new(key.clone())), span);
        self.open();
        let var = self.declare(name, name_span, key.clone(), false, false);
        let entry = self.declare(second, *second_span, item.clone(), false, false);
        self.loop_depth += 1;
        let mut inner = self.block(body);
        self.loop_depth -= 1;
        inner.locals.extend(self.close());
        let index = ExprKind::Index { base: Box::new(read(map.ty.clone(), held)), index: Box::new(read(key, var)) };
        inner.stmts.insert(0, Stmt::Let { local: entry, value: node(index, item, span) });
        let stmts = vec![Stmt::Let { local: held, value: map }, Stmt::ForList { var, list: keys, body: inner }];
        grouped(stmts, self.close(), span)
    }

    /// `for i, item in list` walks the list as it is when the loop starts.
    fn for_positions(
        &mut self,
        (name, name_span): (&str, Span),
        (second, second_span): (&str, Span),
        list: Expr,
        item: Type,
        body: &ast::Block,
    ) -> Stmt {
        let span = list.span;
        self.open();
        let held = self.hidden("for list", list.ty.clone(), false);
        let read = |ty: Type, id| node(ExprKind::Local { id, moved: false }, ty, span);
        let length = ExprKind::Builtin { builtin: Builtin::ListLength, args: vec![read(list.ty.clone(), held)] };
        let end = node(length, Type::Integer, span);
        self.open();
        let var = self.declare(name, name_span, Type::Integer, false, false);
        let entry = self.declare(second, second_span, item.clone(), false, false);
        self.loop_depth += 1;
        let mut inner = self.block(body);
        self.loop_depth -= 1;
        inner.locals.extend(self.close());
        let index =
            ExprKind::Index { base: Box::new(read(list.ty.clone(), held)), index: Box::new(read(Type::Integer, var)) };
        inner.stmts.insert(0, Stmt::Let { local: entry, value: node(index, item, span) });
        let start = node(ExprKind::Integer(0), Type::Integer, span);
        let walk = Stmt::ForRange { var, start, end, body: inner };
        grouped(vec![Stmt::Let { local: held, value: list }, walk], self.close(), span)
    }

    fn is_channel(&self, ty: &Type) -> bool {
        let Type::Named(id) = ty else { return false };
        let template = self.env.instance_of.get(id).map_or(*id, |i| i.0);
        let library = self.library("channels");
        library.and_then(|m| self.env.scopes[m].types.get("Channel")).is_some_and(|s| s.item == template)
    }

    /// `for job in jobs` receives until the channel is closed and empty.
    fn for_received(&mut self, (name, name_span): (&str, Span), channel: Expr, body: &ast::Block) -> Stmt {
        let span = channel.span;
        self.open();
        let held = self.hidden("for channel", channel.ty.clone(), false);
        let read = node(ExprKind::Local { id: held, moved: false }, channel.ty.clone(), span);
        let next = self.method_call(read, "receive", &[], span).unwrap_or_else(|_| unknown(span));
        let item = match &next.ty {
            Type::Optional(item) => (**item).clone(),
            _ => Type::Unknown,
        };
        self.open();
        let var = self.declare(name, name_span, item, false, false);
        self.loop_depth += 1;
        let mut some = self.block(body);
        self.loop_depth -= 1;
        some.locals.extend(self.close());
        let none = Block { stmts: vec![Stmt::Break], locals: Vec::new() };
        let receive = Stmt::MatchOptional { subject: next, binding: Some(var), some, none };
        let body = Block { stmts: vec![receive], locals: Vec::new() };
        let forever = node(ExprKind::Boolean(true), Type::Boolean, span);
        let stmts = vec![Stmt::Let { local: held, value: channel }, Stmt::While { cond: forever, body }];
        grouped(stmts, self.close(), span)
    }

    fn parallel(&mut self, block: &ast::Block) -> Stmt {
        let mut tasks = Vec::new();
        let mut targets = Vec::new();
        for s in &block.stmts {
            let (name, value) = match &s.kind {
                StmtKind::Assign { target, value } => match &target.kind {
                    ast::ExprKind::Name(n) => (Some((n.clone(), target.span)), value),
                    _ => {
                        self.error("parallel", s.span, "in `parallel` each task creates a new variable");
                        continue;
                    }
                },
                StmtKind::Expr(e) => (None, e),
                _ => {
                    self.error("parallel", s.span, "inside `parallel` only `name = call` or calls are allowed");
                    continue;
                }
            };
            let value = self.expr(value, None);
            if lends(&value) {
                self.error("mutability", value.span, "a task cannot change a variable of the block");
            }
            let callable = matches!(
                value.kind,
                ExprKind::Call { .. }
                    | ExprKind::Builtin { .. }
                    | ExprKind::Native { .. }
                    | ExprKind::Foreign { .. }
                    | ExprKind::Apply { .. }
                    | ExprKind::Try { .. }
                    | ExprKind::None
            );
            if !callable {
                self.error("parallel", value.span, "each task is a call");
            }
            targets.push(name.filter(|(n, _)| n != "_"));
            tasks.push(Task { target: None, value });
        }
        // Declared afterwards: a task cannot read another's result.
        for (task, target) in tasks.iter_mut().zip(targets) {
            if let Some((name, span)) = target {
                if self.find(&name).is_some() {
                    self.error("parallel", span, format!("`{name}` already exists; use a new name"));
                }
                task.target = Some(self.declare(&name, span, task.value.ty.clone(), false, true));
            }
        }
        Stmt::Parallel(tasks)
    }

    fn expect_stmt(&mut self, expr: &ast::Expr, fails: Option<&(String, Span)>, span: Span) -> Option<Stmt> {
        if self.fails != Some(Type::Unknown) {
            self.error("test", span, "`expect` only goes inside a `test`");
        }
        let Some((variant, at)) = fails else {
            return Some(Stmt::Expect { cond: self.expr(expr, Some(&Type::Boolean)), span });
        };
        let call = self.expr_raw(expr, None);
        let Some(Type::Named(id)) = call.fails else {
            self.error("test", span, "`expect ... fails` needs a call that can fail");
            return None;
        };
        let index = match &self.env.program.types[id].kind {
            TypeKind::Union(v) => v.iter().position(|v| v.name == *variant),
            _ => None,
        };
        let Some(variant) = index else {
            let ty = self.env.type_name(&Type::Named(id));
            self.error("test", *at, format!("`{ty}` has no variant `{variant}`"));
            return None;
        };
        if let TypeKind::Union(variants) = &self.env.program.types[id].kind {
            let name = variants[variant].name.clone();
            let symbol = self.env.member_symbol(id, &name, crate::index::SymbolKind::Variant);
            self.env.record(*at, symbol);
        }
        Some(Stmt::ExpectFails { call, variant, span })
    }
}

/// Whether control can never reach the end of the block.
fn lends(value: &Expr) -> bool {
    match &value.kind {
        ExprKind::Try { call, .. } => lends(call),
        ExprKind::Call { args, .. } => args.iter().any(|a| matches!(a.kind, ExprKind::Ref(_))),
        _ => false,
    }
}

/// Several statements where one is expected, with their own locals.
pub(super) fn grouped(stmts: Vec<Stmt>, locals: Vec<LocalId>, span: Span) -> Stmt {
    let cond = node(ExprKind::Boolean(true), Type::Boolean, span);
    Stmt::If { cond, then: Block { stmts, locals }, otherwise: Block::default() }
}

pub fn diverges(block: &Block) -> bool {
    block.stmts.iter().any(|s| match s {
        Stmt::Return(_) | Stmt::Fail(_) => true,
        Stmt::If { then, otherwise, .. } => diverges(then) && diverges(otherwise),
        Stmt::MatchUnion { arms, .. } => arms.iter().all(|a| diverges(&a.body)),
        Stmt::MatchOptional { some, none, .. } => diverges(some) && diverges(none),
        Stmt::MatchResult { success, arms, .. } => diverges(success) && arms.iter().all(|a| diverges(&a.body)),
        Stmt::MatchLiteral { arms, default, .. } => diverges(default) && arms.iter().all(|a| diverges(&a.1)),
        Stmt::While { cond, body } => matches!(cond.kind, ExprKind::Boolean(true)) && !breaks(body),
        // `process.exit` never comes back.
        Stmt::Expr(e) => matches!(&e.kind, ExprKind::Call { .. } if e.ty == Type::Never),
        _ => false,
    })
}

fn breaks(block: &Block) -> bool {
    block.stmts.iter().any(|s| match s {
        Stmt::Break => true,
        Stmt::If { then, otherwise, .. } => breaks(then) || breaks(otherwise),
        Stmt::MatchUnion { arms, .. } => arms.iter().any(|a| breaks(&a.body)),
        Stmt::MatchOptional { some, none, .. } => breaks(some) || breaks(none),
        Stmt::MatchResult { success, arms, .. } => breaks(success) || arms.iter().any(|a| breaks(&a.body)),
        Stmt::MatchLiteral { arms, default, .. } => breaks(default) || arms.iter().any(|a| breaks(&a.1)),
        _ => false,
    })
}
