//! Type expressions.
use crate::env::{Env, ModuleRef};
use crate::generics;
use crate::index::SymbolKind;
use ray_hir::{CType, Type, TypeKind};
use ray_source::{Diagnostic, Span};
use ray_syntax::ast::TypeExpr;

pub fn resolve(env: &mut Env, module: usize, expr: &TypeExpr) -> Type {
    let base = resolve_base(env, module, expr);
    if !expr.optional {
        return base;
    }
    Type::Optional(Box::new(base))
}

/// A key has to be comparable by value for as long as it is stored.
pub fn require_key(env: &mut Env, ty: &Type, span: Span) {
    // While types are being declared, one mentioned here may still be empty.
    if !env.types_complete {
        env.key_checks.push((ty.clone(), span));
        return;
    }
    if !keyable(env, ty, &mut Vec::new()) {
        let name = env.type_name(ty);
        env.report(
            Diagnostic::error("type", span, format!("`{name}` cannot be a key"))
                .help("keys are numbers other than `Float`, texts, booleans, and records and unions of those"),
        );
    }
}

fn keyable(env: &Env, ty: &Type, seen: &mut Vec<usize>) -> bool {
    match ty {
        Type::Float | Type::Function(..) | Type::Map(..) => false,
        Type::List(item) | Type::Optional(item) => keyable(env, item, seen),
        Type::Named(id) => {
            if seen.contains(id) {
                return true;
            }
            seen.push(*id);
            match &env.program.types[*id].kind {
                TypeKind::Handle => false,
                TypeKind::Newtype(inner) => keyable(env, inner, seen),
                TypeKind::Record(fields) => fields.iter().all(|f| keyable(env, &f.ty, seen)),
                TypeKind::Union(variants) => variants.iter().flat_map(|v| &v.fields).all(|f| keyable(env, &f.ty, seen)),
            }
        }
        _ => true,
    }
}

/// Whether a value of `ty` can be rebuilt from JSON.
pub fn readable(env: &Env, ty: &Type, seen: &mut Vec<usize>) -> bool {
    match ty {
        // An address read from JSON would be made up.
        Type::Function(..) | Type::Pointer(_) => false,
        Type::List(item) | Type::Optional(item) => readable(env, item, seen),
        Type::Map(key, value) => {
            let simple =
                matches!(**value, Type::Never) || matches!(plain(env, key), Type::Text | Type::Integer | Type::Unknown);
            simple && readable(env, key, seen) && readable(env, value, seen)
        }
        Type::Named(id) => {
            if seen.contains(id) {
                return true;
            }
            seen.push(*id);
            let declared = env.instance_of.get(id).map_or(*id, |i| i.0);
            if env.interfaces.contains_key(&declared) {
                return false;
            }
            match &env.program.types[*id].kind {
                TypeKind::Handle => false,
                TypeKind::Newtype(inner) => readable(env, inner, seen),
                TypeKind::Record(fields) => fields.iter().all(|f| readable(env, &f.ty, seen)),
                TypeKind::Union(variants) => {
                    variants.iter().flat_map(|v| &v.fields).all(|f| readable(env, &f.ty, seen))
                }
            }
        }
        _ => true,
    }
}

/// The type behind the names given to it.
fn plain(env: &Env, ty: &Type) -> Type {
    match ty {
        Type::Named(id) => match &env.program.types[*id].kind {
            TypeKind::Newtype(inner) => plain(env, inner),
            _ => ty.clone(),
        },
        other => other.clone(),
    }
}

/// Whether a function value is anywhere inside, which `==` cannot compare.
pub fn holds_function(env: &Env, ty: &Type, seen: &mut Vec<usize>) -> bool {
    match ty {
        Type::Function(..) => true,
        Type::List(item) | Type::Optional(item) => holds_function(env, item, seen),
        Type::Map(key, value) => holds_function(env, key, seen) || holds_function(env, value, seen),
        Type::Named(id) => {
            if seen.contains(id) {
                return false;
            }
            seen.push(*id);
            match &env.program.types[*id].kind {
                TypeKind::Handle => false,
                TypeKind::Newtype(inner) => holds_function(env, inner, seen),
                TypeKind::Record(fields) => fields.iter().any(|f| holds_function(env, &f.ty, seen)),
                TypeKind::Union(variants) => {
                    variants.iter().flat_map(|v| &v.fields).any(|f| holds_function(env, &f.ty, seen))
                }
            }
        }
        _ => false,
    }
}

/// A channel that could be sent into itself would never be freed.
pub fn holds_itself(env: &Env, start: usize) -> bool {
    let mut stack = vec![(Type::Named(start), false)];
    let mut seen = Vec::new();
    while let Some((ty, sent)) = stack.pop() {
        match ty {
            Type::Named(id) => {
                if id == start && sent {
                    return true;
                }
                if seen.contains(&(id, sent)) {
                    continue;
                }
                seen.push((id, sent));
                match &env.program.types[id].kind {
                    TypeKind::Handle => {
                        // What a `Channel<T>` carries.
                        let carried = env.instance_of.get(&id).map(|i| i.1.clone()).unwrap_or_default();
                        stack.extend(carried.into_iter().map(|t| (t, true)));
                    }
                    TypeKind::Newtype(inner) => stack.push((inner.clone(), sent)),
                    TypeKind::Record(fields) => stack.extend(fields.iter().map(|f| (f.ty.clone(), sent))),
                    TypeKind::Union(variants) => {
                        stack.extend(variants.iter().flat_map(|v| &v.fields).map(|f| (f.ty.clone(), sent)));
                    }
                }
            }
            Type::List(item) | Type::Optional(item) => stack.push((*item, sent)),
            Type::Map(key, value) => {
                stack.push((*key, sent));
                stack.push((*value, sent));
            }
            _ => {}
        }
    }
    false
}

/// Whether a value is data only: nothing in it runs or can change, so it
/// cannot come to hold itself.
pub(crate) fn is_data(env: &Env, ty: &Type) -> bool {
    let mut stack = vec![ty.clone()];
    let mut seen = Vec::new();
    while let Some(ty) = stack.pop() {
        match ty {
            Type::Function(..) => return false,
            Type::Named(id) if !seen.contains(&id) => {
                seen.push(id);
                match &env.program.types[id].kind {
                    TypeKind::Handle => return false,
                    TypeKind::Newtype(inner) => stack.push(inner.clone()),
                    TypeKind::Record(fields) => stack.extend(fields.iter().map(|f| f.ty.clone())),
                    TypeKind::Union(variants) => {
                        stack.extend(variants.iter().flat_map(|v| &v.fields).map(|f| f.ty.clone()));
                    }
                }
            }
            Type::List(item) | Type::Optional(item) => stack.push(*item),
            Type::Map(key, value) => stack.extend([*key, *value]),
            _ => {}
        }
    }
    true
}

/// The last name of a type expression, where its declaration is mentioned.
pub(crate) fn written(expr: &TypeExpr) -> Span {
    let before: usize = expr.path[..expr.path.len() - 1].iter().map(|p| p.len() + 1).sum();
    let start = expr.span.start + before as u32;
    let length = expr.path.last().map_or(0, String::len) as u32;
    Span { start, end: start + length, ..expr.span }
}

/// `Pointer<T>`, `Address` and `Retained<F>`, unless the module declares its
/// own; and the help for a C number written in Ray code.
fn c_boundary(env: &mut Env, module: usize, expr: &TypeExpr, name: &str) -> Option<Type> {
    let scalar = crate::foreign::scalar(name);
    if !matches!(name, "Pointer" | "Address" | "Retained") && scalar.is_none()
        || env.lookup(module, &expr.path, |s| &s.types).is_some()
    {
        return None;
    }
    if let Some(found) = scalar {
        let ray = if matches!(found.ray(), Type::Float) { "Float" } else { "Integer" };
        let message = format!("`{name}` only exists at the C boundary");
        env.report(Diagnostic::error("ffi", expr.span, message).help(format!("write `{ray}` in Ray code")));
        return Some(Type::Unknown);
    }
    let arity = usize::from(name != "Address");
    if expr.args.len() != arity {
        env.report(Diagnostic::error("type", expr.span, format!("`{name}` takes {arity} type parameters")));
        return Some(Type::Unknown);
    }
    let to = match name {
        "Address" => Some(CType::Unit),
        "Pointer" => crate::foreign::pointee(env, module, &expr.args[0]),
        _ => {
            let function = resolve(env, module, &expr.args[0]);
            if !matches!(function, Type::Function(_, _, None) | Type::Unknown) {
                env.report(
                    Diagnostic::error("ffi", expr.args[0].span, "`Retained` takes a function that cannot fail")
                        .help("write `Retained<(Integer) => Unit>`"),
                );
            }
            Some(CType::Function(Box::new(function)))
        }
    };
    Some(to.map_or(Type::Unknown, |to| Type::Pointer(Box::new(to))))
}

fn resolve_base(env: &mut Env, module: usize, expr: &TypeExpr) -> Type {
    if expr.path.iter().any(|p| p == crate::index::CURSOR) {
        // `shapes.|` asks for the types of that module alone.
        let prefix = match expr.path.as_slice() {
            [prefix, last] if last == crate::index::CURSOR => Some(prefix.as_str()),
            _ => None,
        };
        crate::body::offer_types(env, module, prefix);
        return Type::Unknown;
    }
    // Already reported by the parser.
    if expr.path.first().is_some_and(|p| p == ray_syntax::ast::MISSING) {
        return Type::Unknown;
    }
    let name = expr.path.join(".");
    if let Some(ty) = c_boundary(env, module, expr, &name) {
        return ty;
    }
    let mut args: Vec<Type> = expr.args.iter().map(|a| resolve(env, module, a)).collect();
    if name.is_empty() {
        let result = args.pop().unwrap_or(Type::Unknown);
        let fails = expr.fails.as_ref().map(|f| resolve(env, module, f)).filter(|f| *f != Type::Never);
        return Type::Function(args, Box::new(result), fails.map(Box::new));
    }
    if let Some(bound) = env.type_params.get(&name).filter(|_| args.is_empty()) {
        let bound = bound.clone();
        let declared = env.type_param_spans.get(&name).copied();
        let symbol = declared.and_then(|at| env.index.as_ref()?.find(at, SymbolKind::TypeParameter));
        env.record(written(expr), symbol);
        return bound;
    }
    let builtin = match name.as_str() {
        "List" | "Set" => Some(1),
        "Map" => Some(2),
        "Integer" | "Decimal" | "Float" | "Boolean" | "Text" | "Bytes" | "Unit" | "Never" => Some(0),
        _ => None,
    };
    // Named before its arguments are checked, so that it is explained while
    // they are still being written.
    if builtin.is_some() {
        let detail = format!("type {name}");
        let symbol = env.declare_symbol(&name, SymbolKind::Type, None, detail);
        env.record(written(expr), symbol);
    }
    if let Some(arity) = builtin.filter(|a| *a != args.len()) {
        env.report(Diagnostic::error("type", expr.span, format!("`{name}` takes {arity} type parameters")));
        return Type::Unknown;
    }
    match name.as_str() {
        "Integer" => Type::Integer,
        "Decimal" => Type::Decimal,
        "Float" => Type::Float,
        "Boolean" => Type::Boolean,
        "Text" => Type::Text,
        "Bytes" => Type::Bytes,
        "Never" => Type::Never,
        "Unit" => Type::Unit,
        "List" => Type::List(Box::new(args[0].clone())),
        "Map" => {
            require_key(env, &args[0], expr.span);
            Type::Map(Box::new(args[0].clone()), Box::new(args[1].clone()))
        }
        // A set is a map with nothing to hold.
        "Set" => {
            require_key(env, &args[0], expr.span);
            Type::Map(Box::new(args[0].clone()), Box::new(Type::Never))
        }
        _ => match env.lookup(module, &expr.path, |s| &s.types) {
            Some(id) if env.foreign_types.get(&id) == Some(&true) => {
                let message = format!("`{name}` is opaque: only C knows what it holds");
                env.report(Diagnostic::error("ffi", expr.span, message).help(format!("write `Pointer<{name}>`")));
                Type::Unknown
            }
            Some(id) => {
                let symbol = env.type_symbol(id);
                env.record(written(expr), symbol);
                if let [prefix, _] = expr.path.as_slice() {
                    env.record_prefix(module, prefix, expr.span);
                }
                let arity = env.generic_types.get(&id).map_or(0, Vec::len);
                if args.len() != arity {
                    let message = format!("`{name}` takes {arity} type parameters");
                    env.report(Diagnostic::error("type", expr.span, message));
                    Type::Unknown
                } else if arity == 0 {
                    Type::Named(id)
                } else {
                    Type::Named(generics::instance(env, id, args))
                }
            }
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
                let written = Span { end: expr.span.start + name.len() as u32, ..expr.span };
                let scope = &env.scopes[module];
                let builtins = ["Text", "Integer", "Decimal", "Float", "Boolean", "List", "Map", "Set"];
                let known: Vec<&str> =
                    scope.types.keys().chain(env.prelude.types.keys()).map(String::as_str).chain(builtins).collect();
                let prefix = expr.path.first().filter(|_| expr.path.len() == 2);
                let imported = prefix.and_then(|p| env.imports[module].get(p)).map(|&(ModuleRef::User(m), _)| m);
                let library = prefix.filter(|p| imported.is_none() && env.library_names().contains(&p.as_str()));
                let mut d = Diagnostic::error("type", expr.span, format!("the type `{name}` does not exist"));
                d = match (library, imported) {
                    (Some(library), _) => {
                        let listed = env
                            .imported
                            .iter()
                            .any(|((m, _), i)| *m == module && env.input.modules[i.target].path.join(".") == *library);
                        d.help(if listed {
                            format!("add `{}` to the braces of `import {library}`, and write it alone", expr.path[1])
                        } else {
                            format!("add `import {library}`")
                        })
                    }
                    (None, Some(target)) => {
                        let prefix = &expr.path[0];
                        let public = env.scopes[target].types.iter().filter(|t| t.1.public);
                        let public: Vec<String> = public.map(|t| format!("{prefix}.{}", t.0)).collect();
                        d.help(format!("`{prefix}` has no public type `{}`", expr.path[1])).did_you_mean(
                            written,
                            &name,
                            public.iter().map(String::as_str),
                        )
                    }
                    (None, None) => match env.exporter(module, &name) {
                        Some(help) => d.help(help),
                        None => d.help(help).did_you_mean(written, &name, known),
                    },
                };
                env.report(d);
                Type::Unknown
            }
        },
    }
}

/// The representation behind nominal wrappers.
pub fn repr(env: &Env, ty: &Type) -> Type {
    ray_hir::repr(&env.program, ty)
}
