//! Second pass: function and test bodies.
mod assign;
mod call;
mod capture;
mod complete;
mod constant;
mod context;
pub(crate) mod expr;
mod lambda;
mod matching;
mod methods;
mod operators;
pub(crate) mod parallel;
mod reflect;
mod sample;
mod stmt;
mod value;

use crate::env::{Env, Signature};
pub(crate) use context::FnContext;
use ray_hir::{Expr, ExprKind, Test, Type};
use ray_source::{Diagnostic, Span};
use ray_syntax::ast::{self, ItemKind};

/// Prefix of the synthetic tests built from documentation examples.
pub const EXAMPLE: char = '\u{1}';

pub fn offer_types(env: &mut Env, module: usize, prefix: Option<&str>) {
    FnContext::bare(env, module).offer_types(module, prefix);
}

pub fn check_all(env: &mut Env) {
    let input = env.input;
    // Each constant once, so that unused ones are checked too.
    for id in 0..env.constants.len() {
        let constant = env.constants[id];
        if !env.unchanged.contains(&constant.module) {
            FnContext::bare(env, constant.module).constant(id, constant.name_span);
        }
    }
    crate::refine::prepare(env);
    let mut checked = parallel::check(env);
    let mut id = 0;
    // Same order as `collect` declared them.
    for (index, module) in input.modules.iter().enumerate() {
        for item in &module.ast.items {
            if let ItemKind::Function(f) = &item.kind {
                let signature = env.signatures[id].clone();
                let generic = env.generics.get(&id).cloned();
                if let Some(generic) = &generic {
                    let opaque: Vec<Type> = generic.params.iter().map(|p| Type::Named(*p)).collect();
                    crate::generics::bind(env, &f.type_params, &opaque);
                }
                let unchanged = env.unchanged.contains(&index);
                if f.native {
                    // Generic ones are built per instance.
                    if generic.is_none() {
                        native(env, id, f, signature);
                    }
                } else if f.foreign.is_some() {
                    foreign(env, id, f, signature);
                } else if !unchanged {
                    match checked.remove(&id) {
                        Some(found) => found.apply(env, id),
                        None => function(env, index, id, f, signature),
                    }
                } else {
                    let (params, ret, fails) = {
                        let signature = &env.signatures[id];
                        (signature.params.len(), signature.ret.clone(), signature.fails.clone())
                    };
                    let function = &mut env.program.functions[id];
                    function.params = vec![usize::MAX; params];
                    function.ret = ret;
                    function.fails = fails;
                }
                env.type_params.clear();
                if generic.is_some() {
                    // Only its instances are compiled.
                    env.program.functions[id].params.clear();
                    env.program.functions[id].locals.clear();
                    env.program.functions[id].body = Default::default();
                }
                if f.name == "main" && input.modules[index].package == 0 && module.path == ["main"] {
                    entry_point(env, id, f);
                }
                id += 1;
            }
        }
    }
    for (index, module) in input.modules.iter().enumerate() {
        for item in &module.ast.items {
            let ItemKind::Test(f) = &item.kind else { continue };
            if !input.packages[module.package].tests {
                continue;
            }
            if !env.unchanged.contains(&index) {
                test(env, index, f);
            } else if !f.name.starts_with(EXAMPLE) {
                let id = env.program.functions.len();
                env.program.functions.push(ray_hir::Function {
                    name: f.name.clone(),
                    params: Vec::new(),
                    locals: Vec::new(),
                    ret: Type::Unit,
                    fails: Some(Type::Unknown),
                    body: Default::default(),
                    span: f.name_span,
                });
                env.program.tests.push(Test { name: f.name.clone(), function: id });
            }
        }
    }
    // Dispatchers ask for methods of generic types, which may bring more
    // implementers.
    loop {
        instances(env);
        let made = field_defaults(env);
        if !crate::interfaces::complete(env) && !made && env.queue.is_empty() {
            break;
        }
    }
}

/// A function per field default, for whoever reads a value without the field.
/// Checked even when every construction writes it. Whether any type was new.
fn field_defaults(env: &mut Env) -> bool {
    let mut new = false;
    for id in 0..env.program.types.len() {
        let template = env.instance_of.get(&id).map_or(id, |i| i.0);
        if !env.field_defaults.keys().any(|k| k.0 == template) || !env.defaulted.insert(id) {
            continue;
        }
        new = true;
        let variants: Vec<(Option<usize>, Vec<Type>)> = match &env.program.types[id].kind {
            ray_hir::TypeKind::Record(list) => vec![(None, list.iter().map(|f| f.ty.clone()).collect())],
            ray_hir::TypeKind::Union(all) => {
                let types = |v: &ray_hir::Variant| v.fields.iter().map(|f| f.ty.clone()).collect();
                all.iter().enumerate().map(|(i, v)| (Some(i), types(v))).collect()
            }
            _ => Vec::new(),
        };
        let open = crate::generics::mentions(env, &Type::Named(id), &env.opaques);
        for (variant, types) in variants {
            let Some(&(module, fields)) = env.field_defaults.get(&(template, variant)) else { continue };
            if env.unchanged.contains(&module) {
                continue;
            }
            for (position, (field, ty)) in fields.iter().zip(types).enumerate() {
                let Some(default) = &field.default else { continue };
                let mut ctx = FnContext::bare(env, module);
                let value = ctx.default_value(module, default, &ty, default.span);
                let locals = ctx.finish();
                // A template is only checked: its instances are what is built.
                if open {
                    continue;
                }
                let mut function = ray_hir::Function {
                    name: "default".into(),
                    params: Vec::new(),
                    locals,
                    ret: ty,
                    fails: None,
                    body: ray_hir::Block { stmts: vec![ray_hir::Stmt::Return(Some(value))], locals: Vec::new() },
                    span: default.span,
                };
                ray_hir::mark_moves(&mut function);
                let made = env.program.functions.len();
                env.program.functions.push(function);
                env.program.defaults.insert((id, variant.unwrap_or(0), position), made);
            }
        }
    }
    new
}

/// Checks each requested instance; instances may request more.
fn instances(env: &mut Env) {
    while let Some((id, generic, types)) = env.queue.pop() {
        let Some(info) = env.generics.get(&generic).cloned() else { continue };
        let signature = crate::generics::signature(env, generic, &types);
        crate::generics::bind(env, &info.ast.type_params, &types);
        env.in_instance = true;
        if signature.native.as_ref().is_some_and(|n| n.symbol == reflect::FIELDS) {
            if let Some(subject) = types.first() {
                reflect::fields(env, id, subject, signature, info.ast.name_span);
            }
        } else if info.ast.native {
            native(env, id, info.ast, signature);
        } else {
            function(env, info.module, id, info.ast, signature);
        }
        env.in_instance = false;
        env.type_params.clear();
    }
}

/// A function the runtime implements: its body passes the parameters on.
fn native(env: &mut Env, id: usize, f: &ast::Function, signature: Signature) {
    let Some(native) = signature.native.clone() else { return };
    let locals: Vec<ray_hir::Local> = signature
        .params
        .iter()
        .zip(&signature.mutable)
        .map(|((name, ty), &mutable)| ray_hir::Local {
            name: name.clone(),
            ty: ty.clone(),
            mutable,
            pinned: mutable,
            reference: mutable,
        })
        .collect();
    let span = f.name_span;
    let node = |kind, ty| Expr { kind, ty, fails: None, span };
    let args: Vec<Expr> = locals
        .iter()
        .enumerate()
        .map(|(id, local)| match local.mutable {
            // The caller's variable goes on to the runtime.
            true => node(ExprKind::Ref(id), Type::Integer),
            false => node(ExprKind::Local { id, moved: false }, local.ty.clone()),
        })
        .collect();
    // Generic natives receive what they need to know about each type.
    let describe: Vec<Type> =
        if f.type_params.is_empty() { Vec::new() } else { args.iter().map(|a| a.ty.clone()).collect() };
    let hosts = native.host.map(|_| Vec::new());
    let mut call = node(ExprKind::Native { symbol: native.symbol, args, describe, hosts }, signature.ret.clone());
    call.fails = signature.fails.clone();
    let result = match &signature.fails {
        // Failing goes on to the caller of the wrapper.
        Some(_) => node(ExprKind::Try { call: Box::new(call), on_error: None }, signature.ret.clone()),
        None => call,
    };
    let function = &mut env.program.functions[id];
    function.params = (0..locals.len()).collect();
    function.locals = locals;
    function.ret = signature.ret;
    function.fails = signature.fails;
    function.body = ray_hir::Block { stmts: vec![ray_hir::Stmt::Return(Some(result))], locals: Vec::new() };
}

/// A foreign function: its body passes the parameters to the C symbol.
fn foreign(env: &mut Env, id: usize, f: &ast::Function, signature: Signature) {
    let Some(foreign) = signature.foreign.clone() else { return };
    let locals: Vec<ray_hir::Local> = signature
        .params
        .iter()
        .zip(&signature.mutable)
        .map(|((name, ty), &mutable)| ray_hir::Local {
            name: name.clone(),
            ty: ty.clone(),
            mutable,
            pinned: mutable,
            reference: mutable,
        })
        .collect();
    let span = f.name_span;
    let node = |kind, ty| Expr { kind, ty, fails: None, span };
    let args: Vec<Expr> = locals
        .iter()
        .enumerate()
        .map(|(id, local)| match local.mutable {
            true => node(ExprKind::Ref(id), Type::Integer),
            false => node(ExprKind::Local { id, moved: false }, local.ty.clone()),
        })
        .collect();
    let call = node(
        ExprKind::Foreign {
            variadic: foreign.variadic,
            shim: foreign.shim,
            symbol: foreign.symbol,
            address: foreign.address,
            args,
            params: foreign.params,
            result: Box::new(foreign.result),
        },
        signature.ret.clone(),
    );
    let function = &mut env.program.functions[id];
    function.params = (0..locals.len()).collect();
    function.locals = locals;
    function.ret = signature.ret;
    function.fails = None;
    function.body = ray_hir::Block { stmts: vec![ray_hir::Stmt::Return(Some(call))], locals: Vec::new() };
}

fn entry_point(env: &mut Env, id: usize, f: &ast::Function) {
    if !f.params.is_empty() || f.ret.is_some() || !f.type_params.is_empty() {
        env.report(
            Diagnostic::error("type", f.name_span, "`main` takes no parameters and returns nothing")
                .help("read arguments with `process.arguments()`"),
        );
    }
    env.program.main = Some(id);
}

fn function(env: &mut Env, module: usize, id: usize, f: &ast::Function, signature: Signature) {
    let mut ctx = FnContext::new(env, module, signature.ret.clone(), signature.fails.clone(), signature.uses, f);
    ctx.function = Some(id);
    for ((_, ty), p) in signature.params.iter().zip(&f.params) {
        // Checked here too, so that one never used is still right.
        if let Some(default) = &p.default {
            ctx.default_value(module, default, ty, default.span);
            if p.mutable {
                ctx.error("mutability", p.span, "a `mutable` parameter has no default");
            }
        }
    }
    ctx.open();
    let mut params = Vec::new();
    for ((name, ty), p) in signature.params.iter().zip(&f.params) {
        params.push(ctx.declare_parameter(name, p.span, ty.clone(), p.mutable));
    }
    let mut body = ctx.block(&f.body);
    // A `mutable` parameter is the caller's to release.
    let lent: Vec<_> = params.iter().zip(&f.params).filter(|(_, p)| p.mutable).map(|(&id, _)| id).collect();
    body.locals.extend(ctx.close().into_iter().filter(|id| !lent.contains(id)));
    if signature.ret != Type::Unit && !stmt::diverges(&body) {
        let ty = ctx.env.type_name(&signature.ret);
        let mut d =
            Diagnostic::error("type", f.name_span, format!("`{}` does not return `{ty}` on every path", f.name))
                .help("add a `return` at the end");
        if let Some(ast::Stmt { kind: ast::StmtKind::Expr(value), .. }) = f.body.stmts.last() {
            // That line was meant as the result: one error says it all.
            ctx.env.diagnostics.retain(|other| !(other.code == "unused" && other.span == value.span));
            let at = Span { end: value.span.start, ..value.span };
            d = d
                .secondary(value.span, "this value is not returned")
                .note("`return` is always written")
                .help("write `return` before the value")
                .fix(at, "return ");
        }
        ctx.env.report(d);
    }
    let locals = ctx.finish();
    capture::check(env, &locals, &body);
    let function = &mut env.program.functions[id];
    function.params = params;
    function.locals = locals;
    function.ret = signature.ret;
    function.fails = signature.fails;
    function.body = body;
    if env.discard {
        env.forget(id);
    } else {
        ray_hir::mark_moves(function);
    }
}

fn test(env: &mut Env, module: usize, f: &ast::Function) {
    let uses = crate::perms::declared(env, &f.uses);
    // A test may fail with any error type.
    let mut ctx = FnContext::new(env, module, Type::Unit, Some(Type::Unknown), uses, f);
    let body = if f.params.is_empty() { ctx.block(&f.body) } else { ctx.generated(module, f) };
    // A documentation example is type checked and never run.
    let example = f.name.starts_with(EXAMPLE);
    let locals = if example { ctx.finish_lenient() } else { ctx.finish() };
    if example {
        return;
    }
    capture::check(env, &locals, &body);
    let id = env.program.functions.len();
    let mut function = ray_hir::Function {
        name: f.name.clone(),
        params: Vec::new(),
        locals,
        ret: Type::Unit,
        fails: Some(Type::Unknown),
        body,
        span: f.name_span,
    };
    ray_hir::mark_moves(&mut function);
    env.program.functions.push(function);
    if env.discard {
        env.forget(id);
    }
    env.program.tests.push(Test { name: f.name.clone(), function: id });
}
