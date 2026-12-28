//! Type expressions.
use crate::env::Env;
use rose_hir::{Type, TypeKind};
use rose_source::Diagnostic;
use rose_syntax::ast::TypeExpr;

pub fn resolve(env: &mut Env, module: usize, expr: &TypeExpr) -> Type {
    let base = resolve_base(env, module, expr);
    if !expr.optional {
        return base;
    }
    Type::Optional(Box::new(base))
}

fn resolve_base(env: &mut Env, module: usize, expr: &TypeExpr) -> Type {
    let name = expr.path.join(".");
    let mut args: Vec<Type> = expr.args.iter().map(|a| resolve(env, module, a)).collect();
    if name.is_empty() {
        let result = args.pop().unwrap_or(Type::Unknown);
        return Type::Function(args, Box::new(result));
    }
    let arity = match name.as_str() {
        "List" => 1,
        "Map" => 2,
        _ => 0,
    };
    if args.len() != arity {
        env.report(Diagnostic::error("type", expr.span, format!("`{name}` takes {arity} type parameters")));
        return Type::Unknown;
    }
    match name.as_str() {
        "Integer" => Type::Integer,
        "Decimal" => Type::Decimal,
        "Float" => Type::Float,
        "Boolean" => Type::Boolean,
        "Text" => Type::Text,
        "Unit" => Type::Unit,
        "List" => Type::List(Box::new(args[0].clone())),
        "Map" => {
            if !matches!(args[0], Type::Unknown) && !matches!(repr(env, &args[0]), Type::Text | Type::Integer) {
                env.report(Diagnostic::error("type", expr.span, "`Map` keys are `Text` or `Integer`"));
            }
            Type::Map(Box::new(args[0].clone()), Box::new(args[1].clone()))
        }
        _ => match env.lookup(module, &expr.path, |s| &s.types) {
            Some(id) => Type::Named(id),
            None => {
                let help = match name.as_str() {
                    "string" | "String" => "it is written `Text`",
                    "number" => "use `Integer`, `Decimal` or `Float`",
                    "boolean" | "bool" | "Bool" => "it is written `Boolean`",
                    "int" | "Int" => "it is written `Integer`",
                    "void" => "omit the return type",
                    "Array" => "it is written `List<T>`",
                    _ => "declare it with `type`, or import it and use its prefix; it must be `public`",
                };
                env.report(Diagnostic::error("type", expr.span, format!("the type `{name}` does not exist")).help(help));
                Type::Unknown
            }
        },
    }
}

/// The representation behind nominal wrappers.
pub fn repr(env: &Env, ty: &Type) -> Type {
    let mut current = ty.clone();
    // Bounded: a cyclic alias is reported elsewhere.
    for _ in 0..32 {
        let Type::Named(id) = current else { break };
        let TypeKind::Newtype(inner) = &env.program.types[id].kind else { break };
        current = inner.clone();
    }
    current
}
