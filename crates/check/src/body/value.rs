//! `match` used as a value: the last expression of each arm is its result.
use super::context::{FnContext, Yield};
use super::expr::{node, unknown};
use rose_hir::{Block, Expr, ExprKind, Place, Stmt, Type};
use rose_source::Span;
use rose_syntax::ast::{self, StmtKind};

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

    /// The body of a `match` arm, storing its value when one is wanted.
    pub fn arm_block(&mut self, body: &ast::Block) -> Block {
        let Some(mut wanted) = self.yielding.take() else { return self.block(body) };
        self.open();
        let mut stmts = Vec::new();
        for (i, s) in body.stmts.iter().enumerate() {
            let last = i + 1 == body.stmts.len();
            let value = match &s.kind {
                StmtKind::Expr(e) if last => Some(self.expr(e, wanted.ty.as_ref())),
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
        block
    }
}
