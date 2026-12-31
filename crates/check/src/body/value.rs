//! `match` used as a value: the last expression of each arm is its result.
use super::context::{FnContext, Yield};
use super::expr::{node, unknown};
use super::stmt::grouped;
use crate::types::repr;
use ray_hir::{BinaryOp, Block, Expr, ExprKind, Place, Stmt, Type};
use ray_source::{Diagnostic, Span};
use ray_syntax::ast::{self, StmtKind};

impl FnContext<'_, '_> {
    pub fn match_expr(&mut self, subject: &ast::Expr, arms: &[ast::Arm], expected: Option<&Type>, span: Span) -> Expr {
        let result = self.hidden("match", Type::Unknown, true);
        let outer = self.yielding.replace(Yield { result, ty: expected.cloned() });
        let stmt = self.match_stmt(subject, arms, span);
        let ty = std::mem::replace(&mut self.yielding, outer).and_then(|y| y.ty);
        let Some(stmt) = stmt else { return unknown(span) };
        let Some(ty) = ty else {
            self.error("match", span, "this `match` produces no value");
            return unknown(span);
        };
        self.set_type(result, ty.clone());
        node(ExprKind::Match { stmt: Box::new(stmt), result }, ty, span)
    }

    /// `a or b`: either `Boolean`, or a `T?` with what stands in for `none`.
    pub fn or(&mut self, left: &ast::Expr, right: &ast::Expr, span: Span) -> Expr {
        let value = self.expr(left, None);
        let inner = match repr(self.env, &value.ty) {
            Type::Optional(inner) => *inner,
            _ => {
                let l = self.coerce(value, &Type::Boolean);
                let r = self.expr(right, Some(&Type::Boolean));
                let kind = ExprKind::Binary { op: BinaryOp::Or, left: Box::new(l), right: Box::new(r) };
                return node(kind, Type::Boolean, span);
            }
        };
        let result = self.hidden("or", inner.clone(), true);
        self.open();
        let held = self.hidden("or value", inner.clone(), false);
        self.close();
        let store = |value: Expr| {
            let place = Place { local: result, path: Vec::new(), types: Vec::new(), ty: value.ty.clone() };
            Stmt::Assign { place, value }
        };
        let mut ty = inner.clone();
        self.open();
        let otherwise = match &right.kind {
            ast::ExprKind::Exit(exit) => self.stmt(exit),
            _ => {
                let other = self.expr_raw(right, Some(&inner));
                // `a or b or c`: the middle one may still be `none`.
                if other.ty == value.ty {
                    ty = value.ty.clone();
                    Some(store(other))
                } else {
                    Some(store(self.coerce(other, &inner)))
                }
            }
        };
        let none = Block { stmts: otherwise.into_iter().collect(), locals: self.close() };
        let mut found = node(ExprKind::Local { id: held, moved: false }, inner, span);
        if ty != found.ty {
            found = self.coerce(found, &ty);
        }
        let some = Block { stmts: vec![store(found)], locals: vec![held] };
        self.set_type(result, ty.clone());
        let stmt = Stmt::MatchOptional { subject: value, binding: Some(held), some, none };
        node(ExprKind::Match { stmt: Box::new(stmt), result }, ty, span)
    }

    /// `if c { a } else { b }` as a value.
    pub fn if_expr(&mut self, stmt: &ast::Stmt, expected: Option<&Type>, span: Span) -> Expr {
        let StmtKind::If { cond, then, otherwise } = &stmt.kind else { return unknown(span) };
        let cond = self.expr(cond, Some(&Type::Boolean));
        let Some(otherwise) = otherwise else {
            self.error("type", span, "an `if` used as a value needs `else`");
            return unknown(span);
        };
        let result = self.hidden("if", Type::Unknown, true);
        let outer = self.yielding.replace(Yield { result, ty: expected.cloned() });
        let then = self.arm_block(then);
        let otherwise = match &otherwise.kind {
            StmtKind::Block(block) => self.arm_block(block),
            _ => self.arm_block(&ast::Block { stmts: vec![(**otherwise).clone()], span: otherwise.span }),
        };
        let Some(ty) = std::mem::replace(&mut self.yielding, outer).and_then(|y| y.ty) else {
            self.error("type", span, "this `if` produces no value");
            return unknown(span);
        };
        self.set_type(result, ty.clone());
        let stmt = Stmt::If { cond, then, otherwise };
        node(ExprKind::Match { stmt: Box::new(stmt), result }, ty, span)
    }

    /// A list written as a block, or with `if` and `for` among its items: each
    /// value adds one.
    pub fn built_list(&mut self, items: &[ast::Expr], expected: Option<&Type>, span: Span) -> Expr {
        let wanted = match expected {
            Some(Type::Optional(inner)) => Some(&**inner),
            other => other,
        };
        let item = match wanted.map(|t| repr(self.env, t)) {
            Some(Type::List(item)) => Some(*item),
            _ => None,
        };
        let result = self.hidden("list", Type::Unknown, true);
        let outer = self.collecting.replace((result, item));
        let yielding = self.yielding.take();
        self.open();
        let mut stmts = Vec::new();
        for entry in items {
            match &entry.kind {
                ast::ExprKind::Element(stmt) => stmts.extend(self.stmt(stmt)),
                ast::ExprKind::Children(block) => {
                    stmts.extend(block.stmts.iter().filter_map(|s| self.stmt(s)));
                }
                _ => stmts.push(self.element(entry)),
            }
        }
        let locals = self.close();
        self.yielding = yielding;
        let item = std::mem::replace(&mut self.collecting, outer).and_then(|c| c.1).unwrap_or_else(|| {
            self.env.report(
                Diagnostic::error("type", span, "cannot infer what this list holds")
                    .help("annotate it: `name: List<Type> = ...`"),
            );
            Type::Unknown
        });
        let ty = Type::List(Box::new(item));
        self.set_type(result, ty.clone());
        let empty = node(ExprKind::List(Vec::new()), ty.clone(), span);
        let place = Place { local: result, path: Vec::new(), types: Vec::new(), ty: ty.clone() };
        stmts.insert(0, Stmt::Assign { place, value: empty });
        let stmt = grouped(stmts, locals, span);
        node(ExprKind::Match { stmt: Box::new(stmt), result }, ty, span)
    }

    /// One value of the list being built.
    pub fn element(&mut self, e: &ast::Expr) -> Stmt {
        let Some((result, item)) = self.collecting.take() else { return Stmt::Expr(unknown(e.span)) };
        let value = self.expr_raw(e, item.as_ref());
        // Something done on the way, such as a call to `console.write`.
        if value.ty == Type::Unit {
            self.collecting = Some((result, item));
            return Stmt::Expr(value);
        }
        let item = item.unwrap_or_else(|| value.ty.clone());
        let value = self.coerce(value, &item);
        self.collecting = Some((result, Some(item.clone())));
        let list = Type::List(Box::new(item));
        Stmt::Push { place: Place { local: result, path: Vec::new(), types: Vec::new(), ty: list }, value }
    }

    /// The body of a `match` arm, storing its value when one is wanted.
    pub fn arm_block(&mut self, body: &ast::Block) -> Block {
        let Some(mut wanted) = self.yielding.take() else { return self.block(body) };
        let collecting = self.collecting.take();
        self.open();
        let mut stmts = Vec::new();
        for (i, s) in body.stmts.iter().enumerate() {
            let last = i + 1 == body.stmts.len();
            let value = match &s.kind {
                StmtKind::Expr(e) if last => Some(self.expr(e, wanted.ty.as_ref())),
                StmtKind::If { then, otherwise: Some(_), .. }
                    if last && matches!(then.stmts.last(), Some(ast::Stmt { kind: StmtKind::Expr(_), .. })) =>
                {
                    Some(self.if_expr(s, wanted.ty.as_ref(), s.span))
                }
                StmtKind::Match { subject, arms } if last => {
                    let value = self.match_expr(subject, arms, wanted.ty.as_ref(), s.span);
                    Some(match &wanted.ty {
                        Some(ty) => self.coerce(value, ty),
                        None => value,
                    })
                }
                _ => {
                    stmts.extend(self.stmt(s));
                    None
                }
            };
            let Some(value) = value else { continue };
            if value.ty == Type::Unit {
                self.error("match", s.span, "this case produces no value");
                continue;
            }
            let ty = wanted.ty.get_or_insert_with(|| value.ty.clone()).clone();
            let place = Place { local: wanted.result, path: Vec::new(), types: Vec::new(), ty };
            stmts.push(Stmt::Assign { place, value });
        }
        let block = Block { stmts, locals: self.close() };
        let stored = matches!(block.stmts.last(), Some(Stmt::Assign { place, .. }) if place.local == wanted.result);
        let jumps = matches!(block.stmts.last(), Some(Stmt::Break | Stmt::Continue));
        if !stored && !jumps && !super::stmt::diverges(&block) {
            self.error("match", body.span, "this case produces no value");
        }
        self.yielding = Some(wanted);
        self.collecting = collecting;
        block
    }
}
