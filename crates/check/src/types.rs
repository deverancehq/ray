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
    let args: Vec<Type> = expr.args.iter().map(|a| resolve(env, module, a)).collect();
    let arity = match name.as_str() {
        "List" => 1,
        "Map" => 2,
        _ => 0,
    };
    if args.len() != arity {
        env.report(Diagnostic::error("type", expr.span, format!("`{name}` lleva {arity} parámetros de tipo")));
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
                env.report(Diagnostic::error("type", expr.span, "las claves de `Map` son `Text` o `Integer`"));
            }
            Type::Map(Box::new(args[0].clone()), Box::new(args[1].clone()))
        }
        _ => match env.lookup(module, &expr.path, |s| &s.types) {
            Some(id) => Type::Named(id),
            None => {
                let help = match name.as_str() {
                    "string" | "String" => "se escribe `Text`",
                    "number" => "usa `Integer`, `Decimal` o `Float`",
                    "boolean" | "bool" | "Bool" => "se escribe `Boolean`",
                    "int" | "Int" => "se escribe `Integer`",
                    "void" => "omite el tipo de retorno",
                    "Array" => "se escribe `List<T>`",
                    _ => "declara el tipo con `type`, o impórtalo y usa su prefijo; debe ser `public`",
                };
                env.report(Diagnostic::error("type", expr.span, format!("el tipo `{name}` no existe")).help(help));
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
