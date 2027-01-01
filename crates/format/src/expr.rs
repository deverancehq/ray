use crate::printer::Printer;
use ray_syntax::ast::*;

impl Printer<'_> {
    fn lambda_param(&mut self, param: &LambdaParam) {
        self.push(&param.name);
        if let Some(ty) = &param.ty {
            self.push(": ");
            self.type_expr(ty);
        }
    }

    /// The parentheses of a call, with its block when it has one.
    pub fn arguments(&mut self, callee: &Expr, type_args: &[TypeExpr], args: &[Arg]) {
        if !type_args.is_empty() {
            self.list(("<", ">"), type_args, false, |a| a.span, Self::type_expr);
        }
        let (args, children) = match args.split_last() {
            Some((last, rest)) if matches!(last.value.kind, ExprKind::Children(_)) => (rest, Some(last)),
            _ => (args, None),
        };
        let multiline = args.first().is_some_and(|a| self.broken(callee.span.end, a.value.span.start));
        self.list(
            ("(", ")"),
            args,
            multiline,
            |a| a.value.span,
            |p, a| {
                if let Some(name) = &a.name {
                    p.push(&format!("{name}: "));
                }
                if a.mutable {
                    p.push("mutable ");
                }
                p.expr(&a.value);
            },
        );
        if let Some(children) = children {
            self.push(" ");
            self.expr(&children.value);
        }
    }

    pub fn expr(&mut self, e: &Expr) {
        if self.chain(e) || self.logical(e) {
            return;
        }
        match &e.kind {
            // Literals are copied: underscores and escapes stay as written.
            ExprKind::Integer(_) | ExprKind::Number(_) | ExprKind::Text(_) => {
                let text = self.slice(e.span);
                self.push(text);
            }
            ExprKind::Boolean(v) => self.push(if *v { "true" } else { "false" }),
            ExprKind::None => self.push("none"),
            ExprKind::Name(name) => self.push(name),
            ExprKind::Field { base, name, .. } => {
                self.expr(base);
                self.push(&format!(".{name}"));
            }
            ExprKind::Call { callee, type_args, args } => {
                self.expr(callee);
                self.arguments(callee, type_args, args);
            }
            ExprKind::Index { base, index } => {
                self.expr(base);
                self.push("[");
                self.expr(index);
                self.push("]");
            }
            ExprKind::List(items) => {
                let multiline = items.first().is_some_and(|i| self.broken(e.span.start, i.span.start));
                self.list(("[", "]"), items, multiline, |i| i.span, Self::expr);
            }
            ExprKind::Map(entries) if entries.is_empty() => self.push("{}"),
            ExprKind::Map(entries) => {
                let multiline = entries.first().is_some_and(|(k, _)| self.broken(e.span.start, k.span.start));
                self.list(
                    ("{", "}"),
                    entries,
                    multiline,
                    |(k, v)| k.span.to(v.span),
                    |p, (key, value)| {
                        p.expr(key);
                        p.push(": ");
                        p.expr(value);
                    },
                );
            }
            ExprKind::Unary { op, value } => {
                self.push(if *op == UnaryOp::Not { "not " } else { "-" });
                self.expr(value);
            }
            ExprKind::Binary { op, left, right } => {
                self.expr(left);
                // An operator may end a line, never start one with `-`.
                self.push(&format!(" {} ", op.symbol()));
                self.expr(right);
            }
            ExprKind::Set(items) => {
                let multiline = items.first().is_some_and(|i| self.broken(e.span.start, i.span.start));
                self.list(("{", "}"), items, multiline, |i| i.span, Self::expr);
            }
            ExprKind::Recover { call, binding, body, braced, tried } => {
                if *tried {
                    self.push("try ");
                }
                self.expr(call);
                let multiline = self.broken(call.span.end, binding.1.start);
                if multiline {
                    self.indent += 1;
                    self.newline();
                    self.push("or ");
                } else {
                    self.push(" or ");
                }
                self.push(&format!("{} => ", binding.0));
                match body.stmts.first() {
                    Some(stmt) if !*braced => self.stmt(stmt),
                    _ => self.block(body),
                }
                if multiline {
                    self.indent -= 1;
                }
            }
            ExprKind::Try { value, or_fail } => {
                self.push("try ");
                self.expr(value);
                if let Some(or_fail) = or_fail {
                    let multiline = self.broken(value.span.end, or_fail.error.span.start);
                    if multiline {
                        self.indent += 1;
                        self.newline();
                        self.push("or ");
                    } else {
                        self.push(" or ");
                    }
                    if let Some((name, _)) = &or_fail.binding {
                        self.push(&format!("{name} => "));
                    }
                    self.push("fail ");
                    self.expr(&or_fail.error);
                    if multiline {
                        self.indent -= 1;
                    }
                }
            }
            ExprKind::Match { subject, arms } => self.match_block(subject, arms, e.span.end),
            ExprKind::Lambda { params, body, braced } => {
                // The source tells whether a single parameter had parentheses.
                if self.slice(e.span).starts_with('(') {
                    self.list(("(", ")"), params, false, |p| p.span, |p, param| p.lambda_param(param));
                } else if let Some(param) = params.first() {
                    self.lambda_param(param);
                }
                self.push(" => ");
                if *braced {
                    self.block(body);
                } else if let Some(Stmt { kind: StmtKind::Expr(value), .. }) = body.stmts.first() {
                    self.expr(value);
                }
            }
            ExprKind::If(stmt) | ExprKind::Element(stmt)
                if !self.broken(e.span.start, e.span.end)
                    && !self.overflows(e.span.start, e.span.end, |p| p.inline(stmt)) =>
            {
                self.inline(stmt)
            }
            ExprKind::If(stmt) | ExprKind::Element(stmt) | ExprKind::Exit(stmt) => self.stmt(stmt),
            ExprKind::Children(block) => self.block(block),
            ExprKind::Group(inner) => {
                self.push("(");
                self.expr(inner);
                self.push(")");
            }
        }
    }

    /// `if c { a } else { b }` and `for x in y { a }` written on one line stay
    /// on it.
    fn inline(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::If { cond, then, otherwise } => {
                self.push("if ");
                self.expr(cond);
                self.inline_block(then);
                if let Some(other) = otherwise {
                    self.push(" else");
                    match &other.kind {
                        StmtKind::Block(block) => self.inline_block(block),
                        _ => {
                            self.push(" ");
                            self.inline(other);
                        }
                    }
                }
            }
            StmtKind::For { name, value, iterable, body, .. } => {
                self.push(&format!("for {name}"));
                if let Some((value, _)) = value {
                    self.push(&format!(", {value}"));
                }
                self.push(" in ");
                self.expr(iterable);
                self.inline_block(body);
            }
            _ => self.stmt(stmt),
        }
    }

    fn inline_block(&mut self, block: &Block) {
        match block.stmts.as_slice() {
            [Stmt { kind: StmtKind::Expr(value), .. }] => {
                self.push(" { ");
                self.expr(value);
                self.push(" }");
            }
            _ => {
                self.push(" ");
                self.block(block);
            }
        }
    }
}
