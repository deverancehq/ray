//! Type parameters. Generic functions are checked once with opaque types and
//! again for every set of concrete types, so the backend never sees them.
use crate::env::{Env, Signature};
use ray_hir::{Field, Function, Type, TypeDef, TypeKind, Variant};
use ray_source::{Diagnostic, Span};
use std::collections::HashMap;

/// Opaque type parameter to the type it stands for.
pub type Bindings = HashMap<usize, Type>;

/// Enough for any real program; polymorphic recursion would never end.
const MAXIMUM: usize = 2000;

/// One opaque type per parameter: a union with no variants.
pub fn opaques(env: &mut Env, params: &[(String, Span)]) -> Vec<usize> {
    params
        .iter()
        .map(|(name, _)| {
            env.program.types.push(TypeDef { name: name.clone(), kind: TypeKind::Union(Vec::new()) });
            env.opaques.push(env.program.types.len() - 1);
            env.program.types.len() - 1
        })
        .collect()
}

pub fn bind(env: &mut Env, params: &[(String, Span)], types: &[Type]) {
    env.type_params = params.iter().map(|p| p.0.clone()).zip(types.iter().cloned()).collect();
    env.type_param_spans = params.iter().cloned().collect();
    for (name, span) in params {
        let detail = format!("type parameter {name}");
        env.declare_symbol(name, crate::index::SymbolKind::TypeParameter, Some(*span), detail);
    }
}

/// The concrete type `template<args>`.
pub fn instance(env: &mut Env, template: usize, args: Vec<Type>) -> usize {
    if let Some(id) = env.instances.get(&(template, args.clone())) {
        return *id;
    }
    let made = env.instances.len() - env.generic_types.len().min(env.instances.len());
    if made >= MAXIMUM {
        if !env.expanded_too_far {
            env.expanded_too_far = true;
            env.report(Diagnostic::error("type", Span::default(), "this generic type expands without end"));
        }
        return template;
    }
    let base = env.program.types[template].name.clone();
    let shown = args.iter().map(|a| env.type_name(a)).collect::<Vec<_>>().join(", ");
    let id = env.program.types.len();
    env.program.types.push(TypeDef { name: format!("{base}<{shown}>"), kind: TypeKind::Record(Vec::new()) });
    env.instances.insert((template, args.clone()), id);
    env.instance_of.insert(id, (template, args));
    if env.types_defined {
        fill(env, id);
    } else {
        env.pending_types.push(id);
    }
    id
}

pub fn fill_pending(env: &mut Env) {
    while let Some(id) = env.pending_types.pop() {
        fill(env, id);
    }
}

fn fill(env: &mut Env, id: usize) {
    let (template, args) = env.instance_of[&id].clone();
    let bound: Bindings = env.generic_types[&template].iter().copied().zip(args).collect();
    let fields = |env: &mut Env, list: Vec<Field>| {
        list.into_iter().map(|f| Field { ty: substitute(env, &f.ty, &bound), name: f.name }).collect()
    };
    let kind = match env.program.types[template].kind.clone() {
        TypeKind::Record(list) => TypeKind::Record(fields(env, list)),
        TypeKind::Union(variants) => TypeKind::Union(
            variants.into_iter().map(|v| Variant { fields: fields(env, v.fields), name: v.name }).collect(),
        ),
        TypeKind::Newtype(inner) => TypeKind::Newtype(substitute(env, &inner, &bound)),
        TypeKind::Handle => TypeKind::Handle,
    };
    env.program.types[id].kind = kind;
    if env.interfaces_ready {
        crate::interfaces::adopt(env, id);
    }
}

pub fn substitute(env: &mut Env, ty: &Type, bound: &Bindings) -> Type {
    match ty {
        Type::Named(id) => {
            if let Some(found) = bound.get(id) {
                return found.clone();
            }
            let Some((template, args)) = env.instance_of.get(id).cloned() else { return ty.clone() };
            let args: Vec<Type> = args.iter().map(|a| substitute(env, a, bound)).collect();
            Type::Named(instance(env, template, args))
        }
        Type::List(item) => Type::List(Box::new(substitute(env, item, bound))),
        Type::Optional(inner) => Type::Optional(Box::new(substitute(env, inner, bound))),
        Type::Map(k, v) => Type::Map(Box::new(substitute(env, k, bound)), Box::new(substitute(env, v, bound))),
        Type::Function(params, result, fails) => {
            let params = params.iter().map(|p| substitute(env, p, bound)).collect();
            let result = Box::new(substitute(env, result, bound));
            let fails = fails.as_ref().map(|f| substitute(env, f, bound)).filter(|f| *f != Type::Never);
            Type::Function(params, result, fails.map(Box::new))
        }
        _ => ty.clone(),
    }
}

/// Whether any of the `variables` appears in the type.
pub fn mentions(env: &Env, ty: &Type, variables: &[usize]) -> bool {
    match ty {
        Type::Named(id) => {
            variables.contains(id)
                || env.instance_of.get(id).is_some_and(|(_, args)| args.iter().any(|a| mentions(env, a, variables)))
        }
        Type::List(t) | Type::Optional(t) => mentions(env, t, variables),
        Type::Map(k, v) => mentions(env, k, variables) || mentions(env, v, variables),
        Type::Function(p, r, f) => {
            let fails = f.as_ref().is_some_and(|f| mentions(env, f, variables));
            fails || p.iter().any(|p| mentions(env, p, variables)) || mentions(env, r, variables)
        }
        _ => false,
    }
}

pub fn unknown_inside(ty: &Type) -> bool {
    match ty {
        Type::Unknown => true,
        Type::List(t) | Type::Optional(t) => unknown_inside(t),
        Type::Map(k, v) => unknown_inside(k) || unknown_inside(v),
        Type::Function(p, r, f) => {
            f.as_ref().is_some_and(|f| unknown_inside(f)) || p.iter().any(unknown_inside) || unknown_inside(r)
        }
        _ => false,
    }
}

/// Binds the `variables` that make `pattern` equal to `actual`.
pub fn unify(env: &Env, pattern: &Type, actual: &Type, variables: &[usize], bound: &mut Bindings) {
    if unknown_inside(actual) && !matches!(actual, Type::Function(..)) {
        return;
    }
    match (pattern, actual) {
        (Type::Named(id), _) if variables.contains(id) => {
            bound.entry(*id).or_insert_with(|| actual.clone());
        }
        (Type::List(p), Type::List(a)) | (Type::Optional(p), Type::Optional(a)) => unify(env, p, a, variables, bound),
        (Type::Optional(p), a) => unify(env, p, a, variables, bound),
        (Type::Map(pk, pv), Type::Map(ak, av)) => {
            unify(env, pk, ak, variables, bound);
            unify(env, pv, av, variables, bound);
        }
        (Type::Function(pp, pr, pf), Type::Function(ap, ar, af)) => {
            for (p, a) in pp.iter().zip(ap) {
                unify(env, p, a, variables, bound);
            }
            unify(env, pr, ar, variables, bound);
            if let Some(p) = pf {
                unify(env, p, af.as_deref().unwrap_or(&Type::Never), variables, bound);
            }
        }
        (Type::Named(p), Type::Named(a)) => {
            if let (Some((pt, pa)), Some((at, aa))) = (env.instance_of.get(p), env.instance_of.get(a)) {
                if pt == at {
                    for (p, a) in pa.iter().zip(aa) {
                        unify(env, p, a, variables, bound);
                    }
                } else {
                    // A type that is `Collection<Integer>` where `Collection<T>` is asked.
                    for found in env.implements.get(a).into_iter().flatten() {
                        if env.instance_of.get(found).is_some_and(|(t, _)| t == pt) {
                            unify(env, pattern, &Type::Named(*found), variables, bound);
                        }
                    }
                }
            } else if env.instance_of.contains_key(p) {
                for found in env.implements.get(a).into_iter().flatten() {
                    if env.instance_of.get(found).map(|i| i.0) == env.instance_of.get(p).map(|i| i.0) {
                        unify(env, pattern, &Type::Named(*found), variables, bound);
                    }
                }
            }
        }
        _ => {}
    }
}

/// The signature of a generic function for concrete types.
pub fn signature(env: &mut Env, function: usize, types: &[Type]) -> Signature {
    let mut signature = env.signatures[function].clone();
    let params = env.generics[&function].params.clone();
    let bound: Bindings = params.into_iter().zip(types.iter().cloned()).collect();
    signature.params = signature.params.into_iter().map(|(n, t)| (n, substitute(env, &t, &bound))).collect();
    signature.ret = substitute(env, &signature.ret, &bound);
    signature.fails = signature.fails.map(|t| substitute(env, &t, &bound)).filter(|t| *t != Type::Never);
    signature
}

/// The function to call for concrete types, queued for checking once.
pub fn instantiate(env: &mut Env, function: usize, types: &[Type]) -> usize {
    // Only concrete types are ever stored, and most calls repeat one.
    let key = (function, types.to_vec());
    if let Some(&id) = env.function_instances.get(&key) {
        note(env, id, function, types);
        return id;
    }
    // Inside another generic function: only the outer instances are compiled.
    let opaque: Vec<usize> = env.generics.values().flat_map(|g| g.params.clone()).collect();
    if types.iter().any(|t| mentions(env, t, &opaque)) {
        return function;
    }
    let info = env.generics[&function].clone();
    if env.function_instances.len() > MAXIMUM {
        env.report(Diagnostic::error("type", info.ast.name_span, "this generic function expands without end"));
        return function;
    }
    let id = env.program.functions.len();
    let template = &env.program.functions[function];
    env.program.functions.push(Function {
        name: template.name.clone(),
        params: Vec::new(),
        locals: Vec::new(),
        ret: Type::Unit,
        fails: None,
        body: Default::default(),
        span: template.span,
    });
    env.function_instances.insert(key, id);
    env.queue.push((id, function, types.to_vec()));
    note(env, id, function, types);
    id
}

fn note(env: &mut Env, id: usize, function: usize, types: &[Type]) {
    if let Some(log) = &mut env.log {
        log.instance(id, function, types);
    }
}
