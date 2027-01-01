//! `reflect.fields<T>()`: the compiler writes the description of a record where
//! the function would have looked it up.
use crate::env::{Env, Signature};
use ray_hir::{Block, Expr, ExprKind, Stmt, Type, TypeKind};
use ray_source::Span;
use ray_syntax::ast;

/// The native symbol of `reflect.fields`.
pub const FIELDS: &str = "ray_reflect_fields";

pub fn fields(env: &mut Env, id: usize, subject: &Type, signature: Signature, span: Span) {
    let Type::List(item) = &signature.ret else { return };
    let Type::Named(described) = **item else { return };
    let node = |kind, ty| Expr { kind, ty, fails: None, span };
    let text = |value: String| node(ExprKind::Text(value), Type::Text);
    let boolean = |value: bool| node(ExprKind::Boolean(value), Type::Boolean);
    let list = match subject {
        Type::Named(record) => match &env.program.types[*record].kind {
            TypeKind::Record(list) => Some((*record, list.clone())),
            _ => None,
        },
        _ => None,
    };
    let mut items = Vec::new();
    if let Some((record, list)) = list {
        let template = env.instance_of.get(&record).map_or(record, |i| i.0);
        let written = env.records.get(&template).copied().unwrap_or_default();
        for (position, field) in list.iter().enumerate() {
            let declared = written.get(position);
            let (optional, inner) = match &field.ty {
                Type::Optional(inner) => (true, (**inner).clone()),
                other => (false, other.clone()),
            };
            let default = declared.and_then(|f| f.default.as_ref());
            let shown = default.and_then(literal);
            let shown = match shown {
                Some(value) => {
                    node(ExprKind::Some(Box::new(text(value))), Type::Optional(Box::new(Type::Text)))
                }
                None => node(ExprKind::None, Type::Optional(Box::new(Type::Text))),
            };
            let help = declared.and_then(|f| f.doc.clone()).unwrap_or_default();
            let values = vec![
                text(field.name.clone()),
                text(env.type_name(&inner)),
                text(env.type_name(&crate::types::repr(env, &inner))),
                boolean(optional),
                boolean(default.is_none() && !optional),
                shown,
                text(help.trim().to_string()),
            ];
            items.push(node(ExprKind::Record { ty: described, fields: values }, Type::Named(described)));
        }
    }
    env.program.reflected = true;
    let value = node(ExprKind::List(items), signature.ret.clone());
    let function = &mut env.program.functions[id];
    function.params = Vec::new();
    function.locals = Vec::new();
    function.ret = signature.ret;
    function.fails = None;
    function.body = Block { stmts: vec![Stmt::Return(Some(value))], locals: Vec::new() };
}

/// A default as a person would type it; `None` when it is not a literal.
fn literal(value: &ast::Expr) -> Option<String> {
    use ast::ExprKind as A;
    Some(match &value.kind {
        A::Integer(digits) | A::Number(digits) => digits.clone(),
        A::Boolean(value) => value.to_string(),
        A::Name(name) => name.clone(),
        A::Text(segments) => match segments.as_slice() {
            [] => String::new(),
            [ast::TextSegment::Literal(text)] => text.clone(),
            _ => return None,
        },
        A::Unary { op: ast::UnaryOp::Negate, value } => format!("-{}", literal(value)?),
        A::List(items) if items.is_empty() => "[]".into(),
        A::Map(entries) if entries.is_empty() => "{}".into(),
        _ => return None,
    })
}
