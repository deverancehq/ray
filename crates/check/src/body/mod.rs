//! Second pass: function and test bodies.
mod assign;
mod call;
mod complete;
mod constant;
mod context;
mod expr;
mod lambda;
mod matching;
mod methods;
mod operators;
mod stmt;
mod value;

use crate::env::{Env, Signature};
use context::FnContext;
use rose_hir::{Expr, ExprKind, Test, Type};
use rose_source::{Diagnostic, Span};
use rose_syntax::ast::{self, ItemKind};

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
        if !input.unchanged.contains(&constant.module) {
            FnContext::bare(env, constant.module).constant(id, constant.name_span);
        }
    }
    // Defaults of fields are checked even when every construction writes them.
    let mut defaulted: Vec<_> = env.field_defaults.iter().map(|(&key, &value)| (key, value)).collect();
    defaulted.sort_unstable_by_key(|d| d.0);
    for ((ty, variant), (module, fields)) in defaulted {
        let types: Vec<Type> = match &env.program.types[ty].kind {
            rose_hir::TypeKind::Record(list) => list.iter().map(|f| f.ty.clone()).collect(),
            rose_hir::TypeKind::Union(all) => {
                variant.map(|v| all[v].fields.iter().map(|f| f.ty.clone()).collect()).unwrap_or_default()
            }
            _ => Vec::new(),
        };
        if input.unchanged.contains(&module) {
            continue;
        }
        for (field, ty) in fields.iter().zip(types) {
            if let Some(default) = &field.default {
                FnContext::bare(env, module).default_value(module, default, &ty, default.span);
            }
        }
    }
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
                let unchanged = input.unchanged.contains(&index);
                if f.native {
                    // Generic ones are built per instance.
                    if generic.is_none() {
                        native(env, id, f, signature);
                    }
                } else if !unchanged {
                    function(env, index, id, f, signature);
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
            if input.packages[module.package].tests && !input.unchanged.contains(&index) {
                test(env, index, f);
            }
        }
    }
    // Dispatchers ask for methods of generic types, which may bring more
    // implementers.
    loop {
        instances(env);
        if !crate::interfaces::complete(env) && env.queue.is_empty() {
            break;
        }
    }
}

/// Checks each requested instance; instances may request more.
fn instances(env: &mut Env) {
    while let Some((id, generic, types)) = env.queue.pop() {
        let Some(info) = env.generics.get(&generic).cloned() else { continue };
        let signature = crate::generics::signature(env, generic, &types);
        crate::generics::bind(env, &info.ast.type_params, &types);
        env.in_instance = true;
        if info.ast.native {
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
    let locals: Vec<rose_hir::Local> = signature
        .params
        .iter()
        .map(|(name, ty)| rose_hir::Local {
            name: name.clone(),
            ty: ty.clone(),
            mutable: false,
            pinned: false,
            reference: false,
        })
        .collect();
    let span = f.name_span;
    let node = |kind, ty| Expr { kind, ty, fails: None, span };
    let args: Vec<Expr> = locals
        .iter()
        .enumerate()
        .map(|(id, local)| node(ExprKind::Local { id, moved: false }, local.ty.clone()))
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
    function.body = rose_hir::Block { stmts: vec![rose_hir::Stmt::Return(Some(result))], locals: Vec::new() };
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
    let function = &mut env.program.functions[id];
    function.params = params;
    function.locals = locals;
    function.ret = signature.ret;
    function.fails = signature.fails;
    function.body = body;
    rose_hir::mark_moves(function);
}

fn test(env: &mut Env, module: usize, f: &ast::Function) {
    let uses = crate::perms::declared(env, &f.uses);
    // A test may fail with any error type.
    let mut ctx = FnContext::new(env, module, Type::Unit, Some(Type::Unknown), uses, f);
    let body = ctx.block(&f.body);
    // A documentation example is type checked and never run.
    let example = f.name.starts_with(EXAMPLE);
    let locals = if example { ctx.finish_lenient() } else { ctx.finish() };
    if example {
        return;
    }
    let id = env.program.functions.len();
    let mut function = rose_hir::Function {
        name: f.name.clone(),
        params: Vec::new(),
        locals,
        ret: Type::Unit,
        fails: Some(Type::Unknown),
        body,
        span: f.name_span,
    };
    rose_hir::mark_moves(&mut function);
    env.program.functions.push(function);
    env.program.tests.push(Test { name: f.name.clone(), function: id });
}
