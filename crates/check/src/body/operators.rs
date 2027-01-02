use super::context::FnContext;
use super::expr::{node, unknown};
use crate::types::repr;
use ray_hir::{BinaryOp, Expr, ExprKind, Type};
use ray_source::{Diagnostic, Span};
use ray_syntax::ast;

fn is_literal(e: &ast::Expr) -> bool {
    match &e.kind {
        ast::ExprKind::Integer(_) | ast::ExprKind::Number(_) | ast::ExprKind::None => true,
        ast::ExprKind::Group(inner) | ast::ExprKind::Unary { value: inner, .. } => is_literal(inner),
        _ => false,
    }
}

impl FnContext<'_, '_> {
    pub fn unary(&mut self, op: ast::UnaryOp, value: &ast::Expr, expected: Option<&Type>, span: Span) -> Expr {
        match op {
            ast::UnaryOp::Not => {
                let value = self.expr(value, Some(&Type::Boolean));
                node(ExprKind::Not(Box::new(value)), Type::Boolean, span)
            }
            ast::UnaryOp::Negate => {
                let value = self.expr(value, None);
                let value = match expected {
                    Some(e)
                        if is_number_literal(&value) && matches!(repr(self.env, e), Type::Decimal | Type::Float) =>
                    {
                        widen(value, repr(self.env, e))
                    }
                    _ => value,
                };
                // `-1` is one literal: a nominal type over a number judges it negated.
                let target = match expected {
                    Some(Type::Optional(inner)) => Some(&**inner),
                    other => other,
                };
                if let (Some(Type::Named(_)), Some(kind)) = (target, negated(&value.kind)) {
                    return self.literal(kind, value.ty.clone(), expected, span);
                }
                let base = repr(self.env, &value.ty);
                if !self.env.is_number(&base) && base != Type::Unknown {
                    self.error("type", span, "only numbers can be negated");
                }
                let ty = value.ty.clone();
                node(ExprKind::Negate(Box::new(value)), ty, span)
            }
        }
    }

    pub fn binary(
        &mut self,
        op: ast::BinaryOp,
        left: &ast::Expr,
        right: &ast::Expr,
        expected: Option<&Type>,
        span: Span,
    ) -> Expr {
        use ast::BinaryOp as A;
        if op == A::Or {
            return self.or(left, right, span);
        }
        if op == A::And {
            let l = self.expr(left, Some(&Type::Boolean));
            let r = self.expr(right, Some(&Type::Boolean));
            let kind = ExprKind::Binary { op: BinaryOp::And, left: Box::new(l), right: Box::new(r) };
            return node(kind, Type::Boolean, span);
        }
        let arithmetic = matches!(op, A::Add | A::Subtract | A::Multiply | A::Divide | A::Remainder);
        // The result need not hold the condition of a refined `expected`, and
        // a literal judged alone would fail it.
        let hint = match expected {
            _ if !arithmetic => None,
            Some(Type::Optional(inner)) => Some(Type::Optional(Box::new(self.env.unrefined((**inner).clone())))),
            other => other.map(|t| self.env.unrefined(t.clone())),
        };
        // A literal takes the type of the other side.
        let own = |e: &ast::Expr| {
            matches!(e.kind, ast::ExprKind::Name(_) | ast::ExprKind::Field { .. } | ast::ExprKind::Call { .. })
        };
        if op == A::Add {
            let list = self.expr(left, hint.as_ref().filter(|_| !own(left)));
            if matches!(repr(self.env, &list.ty), Type::List(_)) {
                let other = [ast::Arg { name: None, name_span: None, mutable: false, value: right.clone() }];
                return self.library_call("concat", list, &other, span);
            }
        }
        let (l, r) = if is_literal(left) && !is_literal(right) {
            let r = self.expr(right, hint.as_ref().filter(|_| !own(right)));
            let l = self.expr(left, Some(&self.env.unrefined(r.ty.clone())));
            (l, r)
        } else {
            // A name has its own type, and a refined one is only unwrapped
            // once it is an operand.
            let l = self.expr(left, hint.as_ref().filter(|_| !own(left)));
            let other = self.env.unrefined(l.ty.clone());
            let mut r = self.expr(right, if own(right) { None } else { Some(&other) });
            // Both sides are of one type: numbers never mix on their own.
            if own(right) && l.ty != Type::Unknown {
                r.ty = self.env.unrefined(r.ty);
                r = self.coerce(r, &other);
            }
            (l, r)
        };
        if l.ty == Type::Unknown || r.ty == Type::Unknown {
            return unknown(span);
        }
        let (mut l, mut r) = (l, r);
        l.ty = self.env.unrefined(l.ty);
        r.ty = self.env.unrefined(r.ty);
        let base = repr(self.env, &l.ty);
        let numeric = self.env.is_number(&base);
        if matches!(base, Type::Function(..)) {
            self.error("type", span, "functions cannot be compared");
        }
        let valid = match op {
            A::Add | A::Subtract | A::Multiply | A::Divide => numeric,
            A::Remainder => base == Type::Integer,
            A::Less | A::LessEqual | A::Greater | A::GreaterEqual => self.env.is_ordered(&base),
            _ => true,
        };
        if !valid {
            let name = self.env.type_name(&l.ty);
            let mut d = Diagnostic::error("type", span, format!("`{}` does not work on `{name}`", op.symbol()));
            if base == Type::Text && op == A::Add {
                d = d.help("join texts with interpolation: \"{a}{b}\"");
                if let Some((at, replacement)) = interpolation(left, right) {
                    d = d.fix(at, replacement);
                }
            }
            self.env.report(d);
        }
        let ty = if arithmetic { l.ty.clone() } else { Type::Boolean };
        let op = match op {
            A::Add => BinaryOp::Add,
            A::Subtract => BinaryOp::Subtract,
            A::Multiply => BinaryOp::Multiply,
            A::Divide => BinaryOp::Divide,
            A::Remainder => BinaryOp::Remainder,
            A::Equal | A::NotEqual => {
                if crate::types::holds_function(self.env, &l.ty, &mut Vec::new()) {
                    self.error("type", span, "functions cannot be compared");
                }
                if matches!(op, A::Equal) {
                    BinaryOp::Equal
                } else {
                    BinaryOp::NotEqual
                }
            }
            A::Less => BinaryOp::Less,
            A::LessEqual => BinaryOp::LessEqual,
            A::Greater => BinaryOp::Greater,
            A::GreaterEqual => BinaryOp::GreaterEqual,
            A::And | A::Or => unreachable!("handled above"),
        };
        node(ExprKind::Binary { op, left: Box::new(l), right: Box::new(r) }, ty, span)
    }
}

fn is_number_literal(e: &Expr) -> bool {
    matches!(e.kind, ExprKind::Integer(_) | ExprKind::Decimal(_))
}

/// The literal with the opposite sign, for a number literal.
fn negated(kind: &ExprKind) -> Option<ExprKind> {
    Some(match kind {
        ExprKind::Integer(v) => ExprKind::Integer(-v),
        ExprKind::Decimal(v) => ExprKind::Decimal(-v),
        ExprKind::Float(v) => ExprKind::Float(-v),
        _ => return None,
    })
}

fn widen(mut e: Expr, to: Type) -> Expr {
    let value = match e.kind {
        ExprKind::Integer(v) => v as f64,
        ExprKind::Decimal(v) => v as f64 / 1e18,
        _ => return e,
    };
    e.kind = match (&to, &e.kind) {
        (Type::Float, _) => ExprKind::Float(value),
        (Type::Decimal, ExprKind::Integer(v)) => ExprKind::Decimal(i128::from(*v).saturating_mul(10i128.pow(18))),
        _ => return e,
    };
    e.ty = to;
    e
}

/// The edit that turns `a + b` into one text, when both sides are simple.
fn interpolation(left: &ast::Expr, right: &ast::Expr) -> Option<(Span, String)> {
    fn path(e: &ast::Expr) -> Option<String> {
        match &e.kind {
            ast::ExprKind::Name(name) => Some(name.clone()),
            ast::ExprKind::Field { base, name, .. } => Some(format!("{}.{name}", path(base)?)),
            _ => None,
        }
    }
    let literal = |e: &ast::Expr| matches!(e.kind, ast::ExprKind::Text(_));
    // Positions just inside the quotes of a literal.
    let inside_end = Span { start: left.span.end.saturating_sub(1), ..left.span };
    let inside_start = right.span.start + 1;
    match (literal(left), literal(right)) {
        (true, true) => Some((Span { end: inside_start, ..inside_end }, String::new())),
        (true, false) => Some((Span { end: right.span.end, ..inside_end }, format!("{{{}}}\"", path(right)?))),
        (false, true) => Some((Span { end: inside_start, ..left.span }, format!("\"{{{}}}", path(left)?))),
        (false, false) => Some((left.span.to(right.span), format!("\"{{{}}}{{{}}}\"", path(left)?, path(right)?))),
    }
}
