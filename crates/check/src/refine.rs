//! `type Month = Integer where ...`: values of the type always hold the
//! condition. `Month(x)` gives a `Month?`, a literal is judged here and what is
//! read from outside is judged by the runtime.
use crate::body::FnContext;
use crate::env::Env;
use ray_hir::{Block, Expr, ExprKind, Function, Local, Stmt, Type, TypeKind};
use ray_source::{Diagnostic, Span};
use ray_syntax::ast;

#[derive(Clone, Copy)]
pub struct Refinement<'a> {
    pub module: usize,
    pub condition: &'a ast::Expr,
    /// `(self) => condition`.
    pub valid: usize,
    /// `(value) => T?`, what `T(value)` calls.
    pub make: usize,
}

/// Declares the two functions of every refined type, then checks them.
pub fn prepare(env: &mut Env) {
    let found = std::mem::take(&mut env.conditions);
    for &(id, module, condition) in &found {
        let TypeKind::Newtype(base) = env.program.types[id].kind.clone() else { continue };
        if !matches!(base, Type::Integer | Type::Decimal | Type::Float | Type::Text | Type::Unknown) {
            env.report(
                Diagnostic::error("type", condition.span, "`where` refines a number or a text")
                    .help("check the other types in a function"),
            );
            continue;
        }
        let valid = env.program.functions.len();
        env.program.functions.push(empty(condition.span));
        env.program.functions.push(empty(condition.span));
        env.refined.insert(id, Refinement { module, condition, valid, make: valid + 1 });
        env.program.refined.insert(id, valid);
    }
    for &(id, ..) in &found {
        let Some(refinement) = env.refined.get(&id).copied() else { continue };
        let TypeKind::Newtype(base) = env.program.types[id].kind.clone() else { continue };
        check_condition(env, refinement, base.clone());
        make(env, refinement, id, base);
    }
}

fn empty(span: Span) -> Function {
    Function {
        name: "where".into(),
        params: Vec::new(),
        locals: Vec::new(),
        ret: Type::Unit,
        fails: None,
        body: Block::default(),
        span,
    }
}

fn check_condition(env: &mut Env, refinement: Refinement, base: Type) {
    // Without `uses` or `fails`: the condition can only look at the value.
    let mut ctx = FnContext::bare(env, refinement.module);
    ctx.open();
    let value = ctx.declare_parameter("self", refinement.condition.span, base, false);
    let condition = ctx.expr(refinement.condition, Some(&Type::Boolean));
    let locals = ctx.close();
    let mut function = empty(refinement.condition.span);
    function.locals = ctx.finish();
    function.params = vec![value];
    function.ret = Type::Boolean;
    function.body = Block { stmts: vec![Stmt::Return(Some(condition))], locals };
    ray_hir::mark_moves(&mut function);
    env.program.functions[refinement.valid] = function;
}

fn make(env: &mut Env, refinement: Refinement, id: usize, base: Type) {
    let span = refinement.condition.span;
    let expr = |kind, ty| Expr { kind, ty, fails: None, span };
    let named = Type::Named(id);
    let optional = Type::Optional(Box::new(named.clone()));
    let value = |ty: Type| expr(ExprKind::Local { id: 0, moved: false }, ty);
    let call = ExprKind::Call { function: refinement.valid, args: vec![value(base.clone())] };
    let some = expr(ExprKind::Some(Box::new(value(named))), optional.clone());
    let then = Block { stmts: vec![Stmt::Return(Some(some))], locals: Vec::new() };
    let mut function = empty(span);
    function.locals =
        vec![Local { name: "value".into(), ty: base, mutable: false, pinned: false, reference: false }];
    function.params = vec![0];
    function.ret = optional.clone();
    function.body = Block {
        stmts: vec![
            Stmt::If { cond: expr(call, Type::Boolean), then, otherwise: Block::default() },
            Stmt::Return(Some(expr(ExprKind::None, optional))),
        ],
        locals: vec![0],
    };
    ray_hir::mark_moves(&mut function);
    env.program.functions[refinement.make] = function;
}

/// A value known while checking. Decimals are counted in their smallest unit.
#[derive(Clone, PartialEq, PartialOrd)]
pub enum Value {
    Integer(i128),
    Float(f64),
    Text(String),
    Boolean(bool),
}

/// What a condition gives for a literal; `None` if it cannot be known here.
pub fn evaluate(condition: &ast::Expr, value: &Value, scale: i128) -> Option<Value> {
    use ast::BinaryOp as B;
    use ast::ExprKind as A;
    use Value::{Boolean, Float, Integer, Text};
    let eval = |e: &ast::Expr| evaluate(e, value, scale);
    Some(match &condition.kind {
        A::Name(name) if name == "self" => value.clone(),
        A::Integer(digits) => {
            let whole: i128 = digits.replace('_', "").parse().ok()?;
            match value {
                Float(_) => Float(whole as f64),
                Integer(_) => Integer(whole.checked_mul(scale)?),
                _ => Integer(whole),
            }
        }
        A::Field { base, name, .. } if name == "length" => match eval(base)? {
            Text(text) => Integer(text.chars().count() as i128),
            _ => return None,
        },
        A::Unary { op: ast::UnaryOp::Not, value } => match eval(value)? {
            Boolean(b) => Boolean(!b),
            _ => return None,
        },
        A::Unary { op: ast::UnaryOp::Negate, value } => match eval(value)? {
            Integer(v) => Integer(v.checked_neg()?),
            Float(v) => Float(-v),
            _ => return None,
        },
        A::Number(digits) => match value {
            Float(_) => Float(digits.parse().ok()?),
            Integer(_) if scale == 10i128.pow(18) => Integer(crate::body::expr::parse_decimal(digits)?),
            _ => return None,
        },
        A::Text(segments) => match segments.as_slice() {
            [] => Text(String::new()),
            [ast::TextSegment::Literal(s)] => Text(s.clone()),
            _ => return None,
        },
        A::Binary { op, left, right } => {
            let (l, r) = (eval(left)?, eval(right)?);
            match (op, l, r) {
                (B::And, Boolean(a), Boolean(b)) => Boolean(a && b),
                (B::Or, Boolean(a), Boolean(b)) => Boolean(a || b),
                (B::Equal, a, b) => Boolean(a == b),
                (B::NotEqual, a, b) => Boolean(a != b),
                (B::Less, a, b) => Boolean(a < b),
                (B::LessEqual, a, b) => Boolean(a <= b),
                (B::Greater, a, b) => Boolean(a > b),
                (B::GreaterEqual, a, b) => Boolean(a >= b),
                (B::Add, Integer(a), Integer(b)) => Integer(a.checked_add(b)?),
                (B::Subtract, Integer(a), Integer(b)) => Integer(a.checked_sub(b)?),
                (B::Remainder, Integer(a), Integer(b)) => Integer(a.checked_rem(b)?),
                _ => return None,
            }
        }
        _ => return None,
    })
}

impl Env<'_> {
    /// The representation of a refined type, or the type itself: what
    /// arithmetic gives, since a result need not hold the condition.
    pub fn unrefined(&self, ty: Type) -> Type {
        match ty {
            Type::Named(id) if self.refined.contains_key(&id) => crate::types::repr(self, &ty),
            other => other,
        }
    }
}
