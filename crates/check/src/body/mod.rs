//! Second pass: function and test bodies.
mod assign;
mod builtins;
mod call;
mod context;
mod expr;
mod lambda;
mod matching;
mod methods;
mod operators;
mod value;
mod stmt;

use crate::env::Env;
use context::FnContext;
use rose_hir::{Test, Type};
use rose_source::Diagnostic;
use rose_syntax::ast::{self, ItemKind};

/// Prefix of the synthetic tests built from documentation examples.
pub const EXAMPLE: char = '\u{1}';

pub fn check_all(env: &mut Env) {
    let input = env.input;
    let mut id = 0;
    // Same order as `collect` declared them.
    for (index, module) in input.modules.iter().enumerate() {
        for item in &module.ast.items {
            if let ItemKind::Function(f) = &item.kind {
                function(env, index, id, f);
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
            if input.packages[module.package].tests {
                test(env, index, f);
            }
        }
    }
}

fn entry_point(env: &mut Env, id: usize, f: &ast::Function) {
    if !f.params.is_empty() || f.ret.is_some() {
        env.report(
            Diagnostic::error("type", f.name_span, "`main` takes no parameters and returns nothing")
                .help("read arguments with `process.arguments()`"),
        );
    }
    env.program.main = Some(id);
}

fn function(env: &mut Env, module: usize, id: usize, f: &ast::Function) {
    let signature = env.signatures[id].clone();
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
        ctx.env.report(
            Diagnostic::error("type", f.name_span, format!("`{}` does not return `{ty}` on every path", f.name))
                .help("add a `return` at the end"),
        );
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
