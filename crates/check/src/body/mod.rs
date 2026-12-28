//! Second pass: function and test bodies.
mod assign;
mod builtins;
mod call;
mod constant;
mod context;
mod expr;
mod lambda;
mod matching;
mod methods;
mod operators;
mod value;
mod stmt;

use crate::env::{Env, Signature};
use context::FnContext;
use rose_hir::{Test, Type};
use rose_source::{Diagnostic, Span};
use rose_syntax::ast::{self, ItemKind};

/// Prefix of the synthetic tests built from documentation examples.
pub const EXAMPLE: char = '\u{1}';

pub fn check_all(env: &mut Env) {
    let input = env.input;
    // Each constant once, so that unused ones are checked too.
    for id in 0..env.constants.len() {
        let constant = env.constants[id];
        if !input.unchanged.contains(&constant.module) {
            FnContext::bare(env, constant.module).constant(id, constant.name_span);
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
                    native(env, &module.path, id, f, signature);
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
    instances(env);
}

/// Checks each requested instance; instances may request more.
fn instances(env: &mut Env) {
    while let Some((id, generic, types)) = env.queue.pop() {
        let Some(info) = env.generics.get(&generic).cloned() else { continue };
        let signature = crate::generics::signature(env, generic, &types);
        crate::generics::bind(env, &info.ast.type_params, &types);
        env.in_instance = true;
        function(env, info.module, id, info.ast, signature);
        env.in_instance = false;
        env.type_params.clear();
    }
}

/// A function the runtime implements: only its signature is Rose.
fn native(env: &mut Env, path: &[String], id: usize, f: &ast::Function, signature: Signature) {
    let locals: Vec<rose_hir::Local> = signature
        .params
        .iter()
        .map(|(name, ty)| rose_hir::Local { name: name.clone(), ty: ty.clone(), mutable: false })
        .collect();
    let function = &mut env.program.functions[id];
    function.params = (0..locals.len()).collect();
    function.locals = locals;
    function.ret = signature.ret;
    function.fails = signature.fails;
    function.native = Some(format!("rose_{}_{}", path.join("_"), f.name));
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
    ctx.open();
    let mut params = Vec::new();
    for ((name, ty), p) in signature.params.iter().zip(&f.params) {
        params.push(ctx.declare(name, p.span, ty.clone(), false, false));
    }
    let mut body = ctx.block(&f.body);
    body.locals.extend(ctx.close());
    if signature.ret != Type::Unit && !stmt::diverges(&body) {
        let ty = ctx.env.type_name(&signature.ret);
        let mut d = Diagnostic::error("type", f.name_span, format!("`{}` does not return `{ty}` on every path", f.name))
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
        native: None,
        span: f.name_span,
    };
    rose_hir::mark_moves(&mut function);
    env.program.functions.push(function);
    env.program.tests.push(Test { name: f.name.clone(), function: id });
}
